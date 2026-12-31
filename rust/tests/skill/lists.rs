//! The lists of the skill `horizon-games`: HIDL's `docs/guide/reference.md`, which its own test holds in step with the
//! tables of the engine, cut into pages that can be read one at a time.

use std::collections::BTreeMap;

/// The most characters of a page.
pub const MOST: usize = 20_000;

/// The pages with their titles and the sections on them. A section of a component has its name. A whole part is `2D: names in a script`.
const PAGES: &[(&str, &str, &[&str])] = &[
    ("api-actions", "Actions, keys and hooks", &["Actions", "Lifecycle hooks"]),
    ("api-2d-scripts", "2D: settings, entities and names in a script", &["2D: scenes and prefabs", "2D: names in a script"]),
    (
        "api-2d-components",
        "2D: images, bodies, camera and maps",
        &[
            "Sprite2D", "Animator2D", "Text2D", "CharacterBody2D", "RigidBody2D", "Collider2D", "Hitbox2D", "Hurtbox2D", "Camera2D",
            "Tilemap2D", "SpawnPoint2D",
        ],
    ),
    (
        "api-2d-effects",
        "2D: light, particles and sound",
        &["RenderPipeline2D", "Light2D", "ParticleEmitter2D", "AudioSource2D", "AudioListener2D"],
    ),
    ("api-3d-scripts", "3D: settings, entities and names in a script", &["3D: scenes and prefabs", "3D: names in a script"]),
    ("api-3d-models", "3D: models and materials", &["Mesh3D", "PrototypeBlock3D", "Material3D"]),
    (
        "api-3d-physics",
        "3D: bodies and sound",
        &[
            "Collider3D", "RigidBody3D", "CharacterBody3D", "Joint3D", "Breakable3D", "Cut3D", "Ruin3D", "AudioSource3D", "Footsteps3D", "FootstepSound3D",
            "AudioListener3D", "AudioArea3D",
        ],
    ),
    (
        "api-3d-characters",
        "3D: animation, figures and finding a way",
        &[
            "Animator3D", "Locomotion3D", "FootPlacement3D", "Ragdoll3D", "BoneAttachment3D", "NavMesh3D", "NavMeshAgent3D",
        ],
    ),
    ("api-3d-hair", "3D: hair, clothes and secondary motion", &["Hair3D", "Garment3D", "Outfit3D", "SoftMotion3D"]),
    (
        "api-3d-light",
        "3D: camera, light and environment",
        &[
            "Camera3D", "SpringArm3D", "DirectionalLight3D", "OmniLight3D", "SpotLight3D", "Environment3D", "EnvironmentVolume3D",
            "FogVolume3D", "LightProbeVolume3D", "ReflectionProbe3D",
        ],
    ),
    (
        "api-3d-world",
        "3D: terrain, water, roads, buildings and large scenes",
        &[
            "Terrain3D", "TerrainEditLayer3D", "TerrainLayer3D", "TerrainHole3D", "Water3D", "Path3D", "River3D", "Road3D", "PathMesh3D", "Tube3D",
            "FloorPlan3D", "Opening3D", "BlockMesh3D", "KitPiece3D", "Streaming3D", "Area3D",
        ],
    ),
    (
        "api-3d-plants",
        "3D: plants, scattered models, landscapes and particles",
        &[
            "PlantField3D", "PlantKind3D", "Scatter3D", "Landscape3D", "TreeStand3D", "GroundCover3D", "Growth3D", "ParticleEmitter3D",
        ],
    ),
    (
        "api-layouts",
        "Layouts: properties of every element, and the elements of a HUD",
        &[
            "CanvasLayer", "Properties of every element", "label", "button", "toggle", "slider", "progress_bar", "image", "panel", "group",
            "stack", "grid", "include",
        ],
    ),
    (
        "api-layouts-more",
        "Layouts: fields, lists and windows",
        &[
            "scroll", "divider", "spacer", "textbox", "number_box", "list", "dropdown", "selector", "tabs", "collapsible", "readout",
            "meter", "graph", "segments", "badge", "symbol", "notifications", "sparks", "window", "form", "table",
        ],
    ),
    (
        "api-layouts-tools",
        "Layouts: elements for tools",
        &[
            "text_area", "tab_strip", "tree_view", "code_editor", "breadcrumbs", "drawing", "dock_workspace", "code", "color_picker", "menu_bar",
            "status_bar", "title_bar",
        ],
    ),
];

/// What a section begins with, `Sprite2D` for "### `Sprite2D`" and `label` for "### `label` in a layout".
fn name(heading: &str) -> &str {
    let name = heading.trim_start_matches('#').trim();
    name.strip_prefix('`').and_then(|rest| rest.split_once('`')).map_or(name, |(name, _)| name)
}

/// Where a link to a heading goes.
fn anchor(heading: &str) -> String {
    let words = heading.trim_start_matches('#').trim().to_lowercase();
    words.chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ')).map(|c| if c == ' ' { '-' } else { c }).collect()
}

/// The sections by their names. The parts "2D: scenes and prefabs" and "2D: names in a script" stay whole, the other ones
/// fall into one for each component.
fn sections(reference: &str) -> BTreeMap<String, String> {
    let mut sections = BTreeMap::new();
    for part in reference.replace("\r\n", "\n").split("\n## ").skip(1) {
        let (title, text) = part.split_once('\n').expect("a title and its text");
        if title.ends_with(": components") || title.ends_with(": elements") {
            for section in text.split("\n### ").skip(1) {
                let (heading, _) = section.split_once('\n').expect("a heading and its text");
                let before = sections.insert(name(heading).to_owned(), format!("## {}\n", section.trim_end()).replace("\n#### ", "\n### "));
                assert!(before.is_none(), "`{heading}` is there twice");
            }
        } else {
            // The remark for whoever writes the reference isn't for its readers.
            let text = text.split("\n<!--").next().unwrap_or(text);
            sections.insert(title.to_owned(), format!("## {title}\n{}\n", text.trim_end()));
        }
    }
    sections
}

/// All lists by the names of their files.
pub fn pages(reference: &str) -> BTreeMap<String, String> {
    let mut sections = sections(reference);
    let mut pages = BTreeMap::new();
    let mut index = "# Components\n\nWhat an entity can have, with the page of its fields. A component of your own is a `component` or a `behaviour`.\n".to_owned();
    for (file, title, names) in PAGES {
        let mut page = format!("# {title}\n");
        for name in *names {
            if *name == "FloorPlan3D" {
                page += "\n";
                page += include_str!("buildings.md");
            }
            let section = sections.remove(*name).unwrap_or_else(|| panic!("the reference has no `{name}` for {file}.md"));
            page += &format!("\n{section}");
        }
        pages.insert(format!("{file}.md"), page);
        if names.iter().any(|name| name.ends_with("2D") || name.ends_with("3D")) {
            index += &format!("\n## [{title}]({file}.md)\n\n| Component | |\n| --- | --- |\n");
            for name in *names {
                let section = &pages[&format!("{file}.md")];
                let text = section.split_once(&format!("\n## `{name}`\n\n")).expect("it is there").1;
                index += &format!("| `{name}` | {} |\n", text.lines().next().unwrap_or_default());
            }
        }
    }
    assert!(sections.is_empty(), "tests/skill/lists.rs has to say on which page these belong: {:?}", sections.keys());
    pages.insert("components.md".to_owned(), index);
    linked(pages)
}

/// The same with links that lead from page to page.
fn linked(mut pages: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut places = BTreeMap::new();
    for (file, text) in &pages {
        for heading in text.lines().filter(|line| line.starts_with('#')) {
            places.entry(anchor(heading)).or_insert_with(|| file.clone());
        }
    }
    for (file, text) in &mut pages {
        let mut out = String::with_capacity(text.len());
        let mut parts = text.split("](#");
        out += parts.next().unwrap_or_default();
        for part in parts {
            let (to, rest) = part.split_once(')').expect("the end of a link");
            let page = places.get(to).unwrap_or_else(|| panic!("{file} has a link to `{to}`, which is nowhere"));
            out += &if page == file { format!("](#{to}){rest}") } else { format!("]({page}#{to}){rest}") };
        }
        assert!(out.chars().count() <= MOST, "{file} has {} characters, and {MOST} are the most", out.chars().count());
        *text = out;
    }
    pages
}
