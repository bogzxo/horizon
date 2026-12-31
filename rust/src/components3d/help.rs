//! What the fields of the 3D components are for, for an editor to show. The text is the comment above the field in the
//! source, which comes along as text, so that nobody has to write it twice and it can't fall behind.

use std::collections::HashMap;
use std::sync::LazyLock;

const SOURCES: &[&str] = &[
    include_str!("wear.rs"),
    include_str!("../components3d.rs"),
    include_str!("audio_area.rs"),
    include_str!("material.rs"),
    include_str!("outfit.rs"),
    include_str!("environment.rs"),
    include_str!("breaking.rs"),
    include_str!("breaking/cut.rs"),
    include_str!("ruin.rs"),
    include_str!("plant_field.rs"),
    include_str!("plant_kind.rs"),
    include_str!("ground.rs"),
    include_str!("animator.rs"),
    include_str!("attachment.rs"),
    include_str!("limbs.rs"),
    include_str!("locomotion.rs"),
    include_str!("particles.rs"),
    include_str!("ragdoll.rs"),
    include_str!("soft_motion.rs"),
    include_str!("scatter.rs"),
    include_str!("growth.rs"),
    include_str!("roads.rs"),
    include_str!("path_meshes.rs"),
    include_str!("tubes.rs"),
    include_str!("floor_plan.rs"),
    include_str!("block_mesh.rs"),
    include_str!("kit.rs"),
    include_str!("holes.rs"),
    include_str!("steps.rs"),
    include_str!("streaming.rs"),
    include_str!("landscape.rs"),
    include_str!("volume.rs"),
    include_str!("nav_mesh.rs"),
    include_str!("nav_mesh_agent.rs"),
    include_str!("../../crates/horizon-physics3d/src/components.rs"),
    include_str!("../../crates/horizon-physics3d/src/joints.rs"),
    include_str!("../../crates/horizon-nature/src/water.rs"),
    include_str!("../../crates/horizon-nature/src/path.rs"),
    include_str!("../../crates/horizon-nature/src/river.rs"),
    include_str!("../../crates/horizon-nature/src/weather.rs"),
];

/// By the component's name, then by the field's.
static TEXTS: LazyLock<HashMap<&str, HashMap<&str, String>>> = LazyLock::new(|| {
    let mut texts: HashMap<_, HashMap<_, _>> = HashMap::new();
    for (component, field, text) in SOURCES.iter().copied().flat_map(read) {
        texts.entry(component).or_default().insert(field, text);
    }
    texts
});

/// What `field` of `component` is for, both as a document names them. One in a group has its whole name, `fog.density`.
pub fn field_help(component: &str, field: &str) -> Option<&'static str> {
    if let Some((group, name)) = field.split_once('.') {
        // The groups of the environment are structs of their own, and two of them are in the weather.
        return match (component, group) {
            ("Environment3D", "wind") => match name {
                "strength" => field_help("Weather", "wind"),
                "direction" => field_help("Weather", "wind_direction"),
                "gusts" => field_help("Weather", name),
                _ => None,
            },
            ("Environment3D", "weather") => field_help("Weather", name),
            ("Hair3D", _) => field_help("HairRegion3D", name),
            // All parts of a body have the same fields.
            ("SoftMotion3D", _) => field_help("SoftRegion3D", name),
            _ => {
                let whole = component.strip_suffix("3D")?;
                let (first, rest) = group.split_at_checked(1)?;
                field_help(&format!("{whole}{}{rest}3D", first.to_ascii_uppercase()), name)
            }
        };
    }
    // The three that a document calls something else than the source does.
    let field = match (component, field) {
        ("AudioSource3D", "audio") => "clip",
        ("AudioSource3D" | "AudioArea3D" | "Animator3D", "loop") => "looping",
        _ => field,
    };
    TEXTS.get(component)?.get(field).map(String::as_str)
}

fn read(source: &'static str) -> Vec<(&'static str, &'static str, String)> {
    let mut found = vec![];
    let (mut component, mut text) = ("", String::new());
    for line in source.lines() {
        if let Some(name) = line.strip_prefix("pub struct ").and_then(|rest| rest.strip_suffix(" {")) {
            component = name;
            text.clear();
        } else if line == "}" {
            component = "";
        } else if component.is_empty() {
            continue;
        } else if let Some(more) = line.trim_start().strip_prefix("///") {
            text += if text.is_empty() { "" } else { " " };
            text += more.trim();
        } else if let Some((field, _)) = line.strip_prefix("    pub ").and_then(|rest| rest.split_once(':')) {
            let text = std::mem::take(&mut text).replace('`', "");
            if !text.is_empty() {
                found.push((component, field, text));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets2d::Registry;

    #[test]
    fn every_field_of_a_3d_component_says_what_it_is_for() {
        let registry = Registry::standard();
        let names = registry.components().into_iter().map(|component| component.short_name);
        let (mut told, mut silent) = (0, vec![]);
        for name in names.filter(|name| name.ends_with("3D")) {
            for property in registry.properties(&name).unwrap_or_default() {
                match field_help(&name, property.name) {
                    Some(text) => {
                        assert!(text.ends_with('.') && !text.contains('['), "{name}.{}: {text}", property.name);
                        told += 1;
                    }
                    None => silent.push(format!("{name}.{}", property.name)),
                }
            }
        }
        assert!(told > 120, "{told}");
        assert!(silent.is_empty(), "{silent:?}");
        assert_eq!(field_help("PrototypeBlock3D", "no_field"), None);
        assert!(field_help("Environment3D", "wind.strength").is_some_and(|text| text.contains("wind")));
        assert_eq!(field_help("Environment3D", "wind.density"), None);
    }
}
