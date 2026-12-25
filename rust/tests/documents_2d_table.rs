//! What an editor offers in a 2D document is what the engine reads there. The table is part of the language's
//! compiler, which can't look into the engine, so it is compared here.
use hidl_compiler::gameplay::schema::{D2, Member, MemberKind};
use horizon::assets2d::{PropertyKind, Registry, SpawnContext, SpawnReport};
use horizon::scene::World;

/// What the table has on top of the engine's list of properties, with the reason.
const ONLY_IN_THE_TABLE: &[(&str, &str)] = &[
    // Read for every component before its own fields are.
    ("*", "enabled"),
    // For scripts. A document can't say how fast something is already.
    ("CharacterBody2D", "velocity"),
    // Nor how far an animation is.
    ("Animator2D", "time"),
];

fn plain(name: &str) -> String {
    name.replace('_', "").to_ascii_lowercase()
}

/// The word of the language for what the engine reads.
fn type_name(kind: PropertyKind) -> &'static [&'static str] {
    match kind {
        PropertyKind::Float => &["float"],
        PropertyKind::Angle => &["angle"],
        PropertyKind::Int => &["int", "layer", "layers"],
        PropertyKind::MaybeFloat => &["float?"],
        PropertyKind::MaybeInt => &["int?"],
        PropertyKind::Bool => &["bool"],
        PropertyKind::Text | PropertyKind::Asset => &["text", "asset"],
        PropertyKind::Vec2 => &["vec2"],
        PropertyKind::Vec3 | PropertyKind::Euler => &["vec3"],
        PropertyKind::Vec4 => &["vec4"],
        PropertyKind::Array => &["list"],
        PropertyKind::Color => &["color"],
        PropertyKind::Choice(_) => &["choice"],
    }
}

/// The numbers in a value. White is `0xffffff` in the table and four times 1 in the engine.
fn numbers(text: &str) -> Vec<f64> {
    match text.strip_prefix("0x") {
        Some(digits) => {
            let rgb = u32::from_str_radix(digits, 16).unwrap_or_default();
            let part = |shift: u32| f64::from(rgb >> shift & 0xff) / 255.0;
            return vec![part(16), part(8), part(0), 1.0];
        }
        None => {}
    }
    text.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-')))
        .filter_map(|number| number.parse().ok())
        .collect()
}

fn same_value(member: &Member, engine: &str) -> bool {
    // Layers are bits in the engine.
    let table = match member.default {
        "all" => "4294967295",
        "[1]" => "1",
        other => other,
    };
    if table == engine || table.trim_matches('"') == engine.trim_matches('"') {
        return true;
    }
    let (table, engine) = (numbers(table), numbers(engine));
    !table.is_empty()
        && table.len() == engine.len()
        && (table.iter().zip(&engine)).all(|(a, b)| (a - b).abs() <= 1e-3 * a.abs().max(1.0))
}

#[test]
fn a_2d_document_is_offered_what_the_engine_reads() {
    let registry = Registry::standard();
    let mut wrong = Vec::new();
    // A transform belongs to every entity and is not a component there.
    for component in D2.components.iter().filter(|c| c.name != "Transform2D") {
        let name = component.name;
        let Some(known) = registry.properties(name) else {
            wrong.push(format!("the engine has no {name}"));
            continue;
        };
        let mut world = World::new();
        let entity = world.spawn("one");
        let (mut context, mut report) = (SpawnContext::new(None), SpawnReport::default());
        registry.add_component(&mut world, entity, &mut context, name, &[], &mut report);
        for property in &known {
            let own = property.name;
            let member = (component.members.iter()).find(|m| plain(m.name) == plain(own));
            let Some(member) = member else {
                wrong.push(format!("{name}.{own} is not offered"));
                continue;
            };
            if !type_name(property.kind).contains(&member.ty) {
                wrong.push(format!(
                    "{name}.{own} is {:?}, offered as {}",
                    property.kind, member.ty
                ));
            }
            if let PropertyKind::Choice(words) = property.kind
                && words != member.values
            {
                wrong.push(format!(
                    "{name}.{own} can be {words:?}, offered are {:?}",
                    member.values
                ));
            }
            // What is only read while it is made has no value to look at afterwards.
            if let Some(value) = registry.get_property(&world, entity, name, own) {
                let value = horizon::hidl::write_value(&value);
                if !same_value(member, &value) {
                    wrong.push(format!(
                        "{name}.{own} starts as {value}, offered as {}",
                        member.default
                    ));
                }
            }
        }
        for member in component
            .members
            .iter()
            .filter(|m| m.kind == MemberKind::Field)
        {
            let read = known.iter().any(|p| plain(p.name) == plain(member.name));
            let meant = (ONLY_IN_THE_TABLE.iter())
                .any(|&(of, field)| field == member.name && (of == "*" || of == name));
            if !read && !meant {
                wrong.push(format!("{name}.{} is offered and not read", member.name));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
