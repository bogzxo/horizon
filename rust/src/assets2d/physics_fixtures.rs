//! C# fixture factory parameters expressed as structured HIDL data. Material
//! and broad-phase filtering belong to the body, as in PhysicsBodyComponent2D.
use super::{Props, props::*};
use glam::Vec2;
use horizon_hidl::Value;
use horizon_physics2d::{
    ColliderRole as Role, ColliderShape as Shape, PhysicsWorld2D, RigidBody2D,
};
use horizon_scene::World;

type Fixture = (Shape, Role, String, bool);
fn decode(value: &Value) -> Result<Fixture, String> {
    let Value::Object(fields) = value else {
        return Err("expected a fixture object".into());
    };
    let get = |name: &str| find(fields, name);
    let vector = |name: &str| get(name).map(read_vec2).transpose();
    let flag = |name: &str| {
        get(name)
            .map(read_bool)
            .transpose()
            .map(|v| v.unwrap_or(false))
    };
    let positive = |name: &str| -> Result<f32, String> {
        let n = read_float(get(name).ok_or_else(|| format!("missing {name}"))?)?;
        if n > 0. {
            Ok(n)
        } else {
            Err(format!("{name} must be greater than 0"))
        }
    };
    let offset = vector("Offset")?.unwrap_or_default();
    let center = offset + vector("Center")?.unwrap_or_default();
    let points = |minimum| -> Result<Vec<Vec2>, String> {
        let Some(Value::Array(values)) = get("Vertices").or_else(|| get("Points")) else {
            return Err("expected Vertices".into());
        };
        if values.len() < minimum {
            return Err(format!("expected at least {minimum} vertices"));
        }
        values
            .iter()
            .map(|v| read_vec2(v).map(|p| p + offset))
            .collect()
    };
    let name = read_text(get("Shape").ok_or("Shape missing")?)?;
    let shape = match name.to_ascii_lowercase().as_str() {
        "rectangle" | "box" => {
            let size = vector("Size")?.ok_or("Size missing")?;
            if size.min_element() <= 0. {
                return Err("Size must be greater than 0".into());
            }
            let min = match vector("Position")? {
                Some(p) => p + offset,
                None => center - size * 0.5,
            };
            Shape::rectangle(min, size)
        }
        "circle" => Shape::circle(center, positive("Radius")?),
        "capsule" => match (vector("A")?, vector("B")?) {
            (Some(a), Some(b)) => Shape::capsule(a + offset, b + offset, positive("Radius")?),
            (None, None) => {
                Shape::capsule_vertical(center, positive("Width")?, positive("Height")?)
            }
            _ => return Err("a capsule requires both A and B".into()),
        },
        "polygon" => Shape::polygon(points(3)?).ok_or("invalid polygon")?,
        "edge" => Shape::edge(
            points(2)?,
            flag("Closed")?,
            get("Thickness").map(read_float).transpose()?.unwrap_or(0.),
        ),
        "outline" => Shape::outline(points(2)?),
        _ => return Err(format!("unknown fixture shape {name}")),
    };
    let role = if let Some(role) = get("Role") {
        [Role::Solid, Role::Sensor, Role::Particle]
            [read_choice(role, &["Solid", "Sensor", "Particle"])?]
    } else if flag("Trigger")? || flag("Kinematic")? {
        Role::Sensor
    } else if matches!(shape, Shape::Outline { .. }) {
        Role::Particle
    } else {
        Role::Solid
    };
    Ok((
        shape,
        role,
        get("Tag")
            .map(read_text)
            .transpose()?
            .unwrap_or_default()
            .to_owned(),
        flag("OneWay")?,
    ))
}

pub(super) fn apply(body: &mut RigidBody2D, props: &Props) -> Result<(), String> {
    let Some(value) = find(props, "Fixtures") else {
        return Ok(());
    };
    let Value::Array(items) = value else {
        return Err("Fixtures must be an array".into());
    };
    let fixtures = items
        .iter()
        .enumerate()
        .map(|(i, item)| decode(item).map_err(|e| format!("Fixtures[{i}]: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    for (shape, role, tag, one_way) in fixtures {
        body.add_collider(shape, role, tag, one_way)
    }
    Ok(())
}

fn encode((shape, role, tag, one_way): (&Shape, Role, &str, bool)) -> Value {
    let vertices = |points: &[Vec2]| Value::Array(points.iter().copied().map(vec2_value).collect());
    let (name, fields) = match shape {
        Shape::Rectangle { min, max } => (
            "Rectangle",
            vec![
                ("Position", vec2_value(*min)),
                ("Size", vec2_value(*max - *min)),
            ],
        ),
        Shape::Circle { center, radius } => (
            "Circle",
            vec![
                ("Center", vec2_value(*center)),
                ("Radius", number_value(*radius)),
            ],
        ),
        Shape::Capsule { a, b, radius } => (
            "Capsule",
            vec![
                ("A", vec2_value(*a)),
                ("B", vec2_value(*b)),
                ("Radius", number_value(*radius)),
            ],
        ),
        Shape::Polygon { vertices: v, .. } => ("Polygon", vec![("Vertices", vertices(v))]),
        Shape::Edge {
            vertices: v,
            closed,
            half_thickness,
        } => (
            "Edge",
            vec![
                ("Vertices", vertices(v)),
                ("Closed", Value::Bool(*closed)),
                ("Thickness", number_value(*half_thickness * 2.)),
            ],
        ),
        Shape::Outline { points } => ("Outline", vec![("Points", vertices(points))]),
    };
    let role = match role {
        Role::Solid => "Solid",
        Role::Sensor => "Sensor",
        Role::Particle => "Particle",
    };
    let mut props = vec![
        ("Shape".to_owned(), Value::String(name.into())),
        ("Role".into(), Value::String(role.into())),
        ("Tag".into(), Value::String(tag.into())),
        ("OneWay".into(), Value::Bool(one_way)),
    ];
    props.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
    Value::Object(props)
}
pub(super) fn capture(world: &World, body: &RigidBody2D, out: &mut Vec<(String, Value)>) {
    let fixtures: Vec<_> = body
        .fixtures(world.resources.get::<PhysicsWorld2D>())
        .map(encode)
        .collect();
    if !fixtures.is_empty() {
        out.push(("Fixtures".to_owned(), Value::Array(fixtures)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets2d::{Registry, SceneSpec};
    #[test]
    fn fixture_factories_roundtrip_before_and_after_registration() {
        let input=SceneSpec::parse(r#"scene 2d
            namespace Arena;
            entity mixed {
                RigidBody2D body {
                    mass: 2, friction: 0.25, layer: 16, mask: 4294967295, offset: (3, 4), fixtures: [
                        { shape: rectangle, at: (-4, -2), size: (8, 4), one_way: true },
                        { shape: circle, offset: (2, 3), radius: 4, tag: hurt, trigger: true },
                        { shape: capsule, center: (0, 3), width: 2, height: 5 },
                        { shape: polygon, vertices: [(0, 0), (0, 2), (2, 0)] },
                        { shape: edge, vertices: [(-3, 0), (4, 2)], thickness: 1 },
                        { shape: outline, points: [(0, 0), (1, 1)] },
                    ],
                },
            }"#).unwrap();
        let registry = Registry::standard();
        let mut world = World::new();
        let report = input.apply(&mut world, &registry);
        assert!(report.is_clean(), "{report:?}");
        let capture = |w: &World| {
            SceneSpec::capture(w, &registry, "Arena", "Test")
                .spec
                .to_document()
                .map(|document| document.serialize_v2())
                .unwrap()
        };
        let pending = capture(&world);
        world.initialize_all();
        assert_eq!(pending, capture(&world));
        let mut copy = World::new();
        let report = SceneSpec::parse(&pending)
            .unwrap()
            .apply(&mut copy, &registry);
        assert!(report.is_clean(), "{report:?}");
        copy.initialize_all();
        let body = copy.get::<RigidBody2D>(copy.roots()[0]).unwrap();
        let physics = copy.resources.get::<PhysicsWorld2D>().unwrap();
        assert_eq!(physics.world.bodies().count(), 1);
        assert_eq!(body.colliders().len(), 6);
        assert_eq!(
            (
                body.mass,
                body.friction,
                body.filter.layer,
                body.filter.mask
            ),
            (2., 0.25, 16, u32::MAX)
        );
        assert_eq!(body.offset, Vec2::new(3., 4.));
        let fixtures = body.fixtures(Some(physics)).collect::<Vec<_>>();
        assert!(fixtures[0].3);
        assert_eq!((fixtures[1].1, fixtures[1].2), (Role::Sensor, "hurt"));
        assert!(matches!(fixtures[1].0,Shape::Circle{center,..} if *center==Vec2::new(2.,3.)));
        assert_eq!(fixtures[5].1, Role::Particle);
        assert_eq!(pending, capture(&copy));
    }
    #[test]
    fn malformed_fixture_list_is_atomic() {
        let value = Value::Array(vec![
            Value::Object(vec![
                ("Shape".into(), Value::String("Circle".into())),
                ("Radius".into(), Value::Number(2.)),
            ]),
            Value::Object(vec![("Shape".into(), Value::String("Polygon".into()))]),
        ]);
        let mut body = RigidBody2D::new(horizon_physics2d::BodyKind::Dynamic);
        assert!(apply(&mut body, &[("Fixtures".into(), value)]).is_err());
        assert_eq!(body.fixtures(None).count(), 0);
    }
}
