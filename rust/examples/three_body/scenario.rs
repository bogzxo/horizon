use crate::nbody::NBodySystem;

/// Bundled HIDL scenarios from `horizon/samples/ThreeBody/Scenarios`.
pub const BUNDLED_SCENARIOS: [(&str, &str); 3] = [
    (
        "triangle-spin",
        include_str!("../../../samples/ThreeBody/Scenarios/triangle-spin.hor"),
    ),
    (
        "heavy-sun-two-planets",
        include_str!("../../../samples/ThreeBody/Scenarios/heavy-sun-two-planets.hor"),
    ),
    (
        "binary-and-intruder",
        include_str!("../../../samples/ThreeBody/Scenarios/binary-and-intruder.hor"),
    ),
];

#[derive(Clone, Debug)]
pub struct BodyData {
    pub name: String,
    pub mass: f64,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub radius: f64,
    pub kind: String,
    pub luminosity: f64,
    pub color: [f32; 4],
}

impl Default for BodyData {
    fn default() -> Self {
        Self {
            name: String::new(),
            mass: 1.0,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            radius: 0.0,
            kind: "Body".to_owned(),
            luminosity: 0.0,
            color: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScenarioData {
    pub name: String,
    pub integrator: String,
    pub collisions: String,
    pub time_scale: f64,
    pub units: String,
    pub bodies: Vec<BodyData>,
}

impl Default for ScenarioData {
    fn default() -> Self {
        Self {
            name: String::new(),
            integrator: "VelocityVerlet".to_owned(),
            collisions: "None".to_owned(),
            time_scale: 1.0,
            units: String::new(),
            bodies: Vec::new(),
        }
    }
}

pub fn capture_scenario(name: &str, sim: &NBodySystem) -> ScenarioData {
    ScenarioData {
        name: name.to_owned(),
        integrator: sim.integrator.as_str().to_owned(),
        collisions: sim.collisions.as_str().to_owned(),
        time_scale: sim.time_scale(),
        units: sim.units.map(|u| u.name.to_owned()).unwrap_or_default(),
        bodies: sim
            .bodies()
            .iter()
            .map(|b| BodyData {
                name: b.name.clone(),
                mass: b.mass,
                x: b.x,
                y: b.y,
                vx: b.vx,
                vy: b.vy,
                radius: b.radius,
                kind: b.kind.as_str().to_owned(),
                luminosity: b.luminosity,
                color: [b.color.x, b.color.y, b.color.z, b.color.w],
            })
            .collect(),
    }
}

#[cfg(feature = "assets")]
pub fn parse_hidl_scenario(source: &str) -> Option<ScenarioData> {
    use horizon::hidl::{Value, parse};

    let root = parse(source).ok()?;
    let scenario = root.get("scenario").unwrap_or(&root);
    let obj = scenario.as_object()?;
    let get = |k: &str| -> Option<&Value> {
        obj.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(k))
            .map(|(_, v)| v)
    };

    // Reject the whole document before touching the running simulation.
    // Optional fields may be absent, but present fields must have the right type.
    let number = |v: Option<&Value>, default: f64| {
        let n = match v {
            Some(v) => v.as_f64()?,
            None => default,
        };
        n.is_finite().then_some(n)
    };
    fn text(v: Option<&Value>, default: &str) -> Option<String> {
        Some(
            match v {
                Some(v) => v.as_str()?,
                None => default,
            }
            .to_owned(),
        )
    }
    let mut data = ScenarioData {
        name: text(get("name"), "")?,
        integrator: text(get("integrator"), "VelocityVerlet")?,
        collisions: text(get("collisions"), "None")?,
        time_scale: number(get("timeScale"), 1.)?,
        units: text(get("units"), "")?,
        bodies: Vec::new(),
    };
    crate::nbody::Integrator::parse(&data.integrator)?;
    crate::nbody::CollisionMode::parse(&data.collisions)?;
    if !data.units.is_empty() {
        crate::units::UnitSystem::named(&data.units)?;
    }
    if data.time_scale <= 0. {
        return None;
    }
    let bodies = get("bodies")?.as_array()?;
    if bodies.is_empty() {
        return None;
    }
    for item in bodies {
        let fields = item.as_object()?;
        let f = |k: &str| {
            fields
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(k))
                .map(|(_, v)| v)
        };
        let color = match f("color") {
            None => [1.; 4],
            Some(Value::Array(c)) if c.len() == 4 => [
                c[0].as_f64()? as f32,
                c[1].as_f64()? as f32,
                c[2].as_f64()? as f32,
                c[3].as_f64()? as f32,
            ],
            Some(Value::Vector(c)) if c.len() == 4 => [c[0], c[1], c[2], c[3]],
            _ => return None,
        };
        let body = BodyData {
            name: text(f("name"), "")?,
            mass: number(f("mass"), f64::NAN)?,
            x: number(f("x"), f64::NAN)?,
            y: number(f("y"), f64::NAN)?,
            vx: number(f("vx"), 0.)?,
            vy: number(f("vy"), 0.)?,
            radius: number(f("radius"), 0.)?,
            kind: text(f("kind"), "Body")?,
            luminosity: number(f("luminosity"), 0.)?,
            color,
        };
        crate::units::BodyKind::parse(&body.kind)?;
        if body.mass <= 0.
            || body.radius < 0.
            || body.luminosity < 0.
            || !color.iter().all(|n| n.is_finite())
        {
            return None;
        }
        data.bodies.push(body);
    }
    Some(data)
}

#[cfg(not(feature = "assets"))]
pub fn parse_hidl_scenario(_source: &str) -> Option<ScenarioData> {
    None
}

#[cfg(feature = "assets")]
pub fn serialize_hidl_scenario(data: &ScenarioData) -> String {
    use horizon::hidl::{Value, write_value};
    let bodies = Value::Array(
        data.bodies
            .iter()
            .map(|b| {
                Value::Object(vec![
                    ("name".to_owned(), Value::String(b.name.clone())),
                    ("mass".to_owned(), Value::Number(b.mass)),
                    ("x".to_owned(), Value::Number(b.x)),
                    ("y".to_owned(), Value::Number(b.y)),
                    ("vx".to_owned(), Value::Number(b.vx)),
                    ("vy".to_owned(), Value::Number(b.vy)),
                    ("radius".to_owned(), Value::Number(b.radius)),
                    ("kind".to_owned(), Value::String(b.kind.clone())),
                    ("luminosity".to_owned(), Value::Number(b.luminosity)),
                    (
                        "color".to_owned(),
                        Value::Array(b.color.iter().map(|&v| Value::Number(v as f64)).collect()),
                    ),
                ])
            })
            .collect(),
    );
    let root = Value::Object(vec![
        ("name".to_owned(), Value::String(data.name.clone())),
        (
            "integrator".to_owned(),
            Value::String(data.integrator.clone()),
        ),
        (
            "collisions".to_owned(),
            Value::String(data.collisions.clone()),
        ),
        ("timeScale".to_owned(), Value::Number(data.time_scale)),
        ("units".to_owned(), Value::String(data.units.clone())),
        ("bodies".to_owned(), bodies),
    ]);
    format!("let scenario = {};\n", write_value(&root))
}

#[cfg(not(feature = "assets"))]
pub fn serialize_hidl_scenario(_data: &ScenarioData) -> String {
    String::new()
}

#[cfg(any(test, target_arch = "wasm32"))]
fn saved_name(name: &str) -> bool {
    name.strip_prefix("saved-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(any(test, target_arch = "wasm32"))]
fn indexed_names(index: &str) -> Vec<String> {
    let mut names: Vec<_> = index
        .lines()
        .filter(|n| saved_name(n))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

pub fn load_named_scenario(name: &str) -> Option<ScenarioData> {
    if let Some((_, src)) = BUNDLED_SCENARIOS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
    {
        return parse_hidl_scenario(src);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = std::path::PathBuf::from("Scenarios").join(format!("{name}.hor"));
        if let Ok(text) = std::fs::read_to_string(path) {
            return parse_hidl_scenario(&text);
        }
    }
    #[cfg(target_arch = "wasm32")]
    if saved_name(name) {
        use horizon::desktop::PlatformStorage;
        let root = PlatformStorage::data("ThreeBody").ok()?;
        return parse_hidl_scenario(
            &PlatformStorage::read_to_string(&root.join(format!("{name}.hor"))).ok()?,
        );
    }
    None
}

pub fn list_scenarios() -> Vec<String> {
    let mut names: Vec<String> = BUNDLED_SCENARIOS
        .iter()
        .map(|(n, _)| (*n).to_owned())
        .collect();
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(entries) = std::fs::read_dir("Scenarios") {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("hor")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && !names.iter().any(|n| n.eq_ignore_ascii_case(stem))
            {
                names.push(stem.to_owned());
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Ok(root) = horizon::desktop::PlatformStorage::data("ThreeBody")
        && let Ok(index) =
            horizon::desktop::PlatformStorage::read_to_string(&root.join("index.txt"))
    {
        names.extend(indexed_names(&index));
    }
    names.sort_by_key(|a| a.to_ascii_lowercase());
    names
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_scenario(name: &str, sim: &NBodySystem) -> Result<(), String> {
    let data = capture_scenario(name, sim);
    let text = serialize_hidl_scenario(&data);
    if text.is_empty() {
        return Err("HIDL assets feature disabled".to_owned());
    }
    let dir = std::path::Path::new("Scenarios");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.hor"));
    use std::io::Write;
    let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
    if let Err(e) = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub fn save_scenario(name: &str, sim: &NBodySystem) -> Result<(), String> {
    use horizon::desktop::PlatformStorage;
    let root = PlatformStorage::data("ThreeBody").map_err(|e| e.to_string())?;
    let text = serialize_hidl_scenario(&capture_scenario(name, sim));
    if text.is_empty() {
        return Err("HIDL assets feature disabled".into());
    }
    let index = root.join("index.txt");
    let mut entries = match PlatformStorage::read_to_string(&index) {
        Ok(v) => v,
        Err(e) if e.is_not_found() => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    if !PlatformStorage::current().capabilities().persistent {
        return Err("Persistent storage unavailable".into());
    }
    let path = root.join(format!("{name}.hor"));
    // An orphaned payload must never be overwritten by a damaged index.
    match PlatformStorage::read_to_string(&path) {
        Err(e) if e.is_not_found() => {}
        Err(e) => return Err(e.to_string()),
        Ok(_) => return Err(format!("{name} already exists")),
    }
    if entries.lines().any(|line| !saved_name(line)) {
        return Err("Invalid scenario index".into());
    }
    if !entries.is_empty() && !entries.ends_with('\n') {
        entries.push('\n');
    }
    entries.push_str(name);
    entries.push('\n');
    PlatformStorage::write_string(&path, &text).map_err(|e| e.to_string())?;
    if let Err(e) = PlatformStorage::write_string(&index, &entries) {
        PlatformStorage::delete(&path)
            .map_err(|rollback| format!("{e}; cleanup failed: {rollback}"))?;
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(all(test, feature = "assets"))]
mod tests {
    use super::*;
    use crate::presets::{Preset, all_presets};

    #[test]
    fn every_preset_round_trips_its_state() {
        for info in all_presets() {
            let mut sim = NBodySystem::new(info.preset);
            sim.set_time_scale(2.);
            sim.step_once();
            let before = capture_scenario("saved-001", &sim);
            let text = serialize_hidl_scenario(&before);
            let decoded = parse_hidl_scenario(&text).unwrap_or_else(|| panic!("{text}"));
            let mut copy = NBodySystem::new(Preset::Chaotic);
            copy.load_scenario(&decoded);
            assert_eq!(copy.integrator, sim.integrator);
            assert_eq!(copy.collisions, sim.collisions);
            assert_eq!(copy.time_scale(), sim.time_scale());
            assert_eq!(copy.units.map(|u| u.name), sim.units.map(|u| u.name));
            assert_eq!(copy.bodies().len(), sim.bodies().len());
            for (a, b) in copy.bodies().iter().zip(sim.bodies()) {
                assert_eq!(a.name, b.name);
                assert_eq!(a.kind, b.kind);
                assert_eq!(a.color, b.color);
                for (got, want) in [
                    (a.mass, b.mass),
                    (a.x, b.x),
                    (a.y, b.y),
                    (a.vx, b.vx),
                    (a.vy, b.vy),
                    (a.radius, b.radius),
                    (a.luminosity, b.luminosity),
                ] {
                    assert!(
                        (got - want).abs() <= 1e-12 * want.abs().max(1.),
                        "{}: {got} != {want}",
                        a.name
                    );
                }
            }
        }
    }

    #[test]
    fn incomplete_or_invalid_documents_are_not_loadable() {
        for body in [
            "",
            "null",
            "{}",
            "{mass:-1,x:1,y:2}",
            r#"{mass:1,x:1,y:2,vx:"oops"}"#,
            "{mass:1,x:1,y:2}, false",
            "{mass:1,x:1,y:2,color:[1,2]}",
        ] {
            let text = format!("let scenario = {{ bodies: [{body}] }};");
            assert!(parse_hidl_scenario(&text).is_none(), "{text}");
        }
        assert!(parse_hidl_scenario("let scenario = {};").is_none());
        assert_eq!(
            indexed_names("saved-001\nsaved-\nsaved-001\n../escape\nsaved-012"),
            ["saved-001", "saved-012"]
        );
    }

    #[test]
    fn saved_figure_eight_retains_energy_over_ten_periods() {
        let mut sim = NBodySystem::new(Preset::FigureEight);
        let text = serialize_hidl_scenario(&capture_scenario("saved-001", &sim));
        sim.load_scenario(&parse_hidl_scenario(&text).unwrap());
        sim.run_to(6.32591398 * 10.);
        assert!(sim.time >= 63.25);
        assert!(sim.energy_drift().abs() < 1e-9, "{}", sim.energy_drift());
    }
}
