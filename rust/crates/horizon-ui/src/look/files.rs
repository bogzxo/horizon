//! What a file is, by its name, and how it looks. A tree of files, the tabs and the lists all ask here, so that a file is the
//! same thing everywhere.

use std::path::Path;
use std::sync::LazyLock;

use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, devicon_char};

use super::{Family, Icon, icon, parts};
use crate::theme::{READABLE_CONTRAST, Theme, ensure_contrast};

/// What stands before the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Own(Icon, Family),
    /// The logo of a language with its color, as people know it.
    Logo(&'static str, [u8; 3]),
}

/// What a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    sign: Sign,
    /// What a card says below its name.
    pub word: &'static str,
}

impl Kind {
    const fn own(icon: Icon, family: Family, word: &'static str) -> Self {
        Self {
            sign: Sign::Own(icon, family),
            word,
        }
    }

    const fn logo(name: &'static str, color: [u8; 3], word: &'static str) -> Self {
        Self {
            sign: Sign::Logo(name, color),
            word,
        }
    }

    /// Whether it holds entities, as a scene and a prefab do.
    #[must_use]
    pub fn is_scene(self) -> bool {
        matches!(self.sign, Sign::Own(Icon::SCENE | Icon::PREFAB, _))
    }

    /// What it is, for whoever puts files of one kind together. `None` for a language with a logo of its own.
    #[must_use]
    pub const fn family(self) -> Option<Family> {
        match self.sign {
            Sign::Own(_, family) => Some(family),
            Sign::Logo(..) => None,
        }
    }

    /// The color of its icon, which reads on a card and on a panel.
    #[must_use]
    pub fn color(self, theme: &Theme) -> Color {
        match self.sign {
            Sign::Own(_, family) => theme.kind(family),
            Sign::Logo(_, [r, g, b]) => {
                ensure_contrast(Color::rgb8(r, g, b), theme.card(), READABLE_CONTRAST)
            }
        }
    }

    /// Its icon in the middle of `area`.
    pub fn paint(self, canvas: &mut Canvas, area: Rect, px: f32, ink: Color) {
        static LOGOS: LazyLock<Font> = LazyLock::new(Font::devicons);
        match self.sign {
            Sign::Own(icon, _) => parts::sign(canvas, area, icon, px, ink),
            Sign::Logo(name, _) => parts::glyph(
                canvas,
                area,
                &LOGOS,
                devicon_char(name).unwrap_or_default(),
                px,
                ink,
            ),
        }
    }
}

const FILE: Kind = Kind::own(Icon::FILE, Family::Other, "file");
const IMAGE: Kind = Kind::own(Icon::SPRITE, Family::Material, "image");
/// What an image is for, where the place it lies in says it.
pub const TEXTURE: Kind = Kind::own(Icon::SPRITE, Family::Material, "texture");
pub const PAINT_MAP: Kind = Kind::own(Icon::TERRAIN, Family::Material, "paint map");
const MODEL: Kind = Kind::own(Icon::MESH, Family::Model, "model");
const SOUND: Kind = Kind::own(Icon::SOUND, Family::Sound, "sound");
const TILE_MAP: Kind = Kind::own(Icon::LAYERS, Family::Scene, "tilemap");
pub const TILE_SET: Kind = Kind::own(Icon::LAYERS, Family::Scene, "tile set");
const FONT: Kind = Kind::own(Icon::FILE, Family::Other, "font");
const RUST: Kind = Kind::logo("rust", [222, 166, 133], "Rust");
const C_SHARP: Kind = Kind::logo("csharp", [176, 122, 217], "C#");
const F_SHARP: Kind = Kind::logo("fsharp", [92, 176, 209], "F#");
const DOTNET: Kind = Kind::logo("visualstudio", [158, 107, 222], ".NET project");
const PYTHON: Kind = Kind::logo("python", [92, 153, 217], "Python");
const MARKDOWN: Kind = Kind::logo("markdown", [115, 179, 224], "Markdown");
const TYPESCRIPT: Kind = Kind::logo("typescript", [74, 143, 227], "TypeScript");
const JAVASCRIPT: Kind = Kind::logo("javascript", [242, 217, 77], "JavaScript");
const HTML: Kind = Kind::logo("html", [230, 97, 56], "HTML");
const SASS: Kind = Kind::logo("sass", [204, 102, 153], "Sass");
const YAML: Kind = Kind::logo("yaml", [217, 102, 115], "YAML");
const CPP: Kind = Kind::logo("cpp", [92, 140, 189], "C++");
const KOTLIN: Kind = Kind::logo("kotlin", [158, 115, 230], "Kotlin");
const SHELL: Kind = Kind::logo("bash", [138, 224, 82], "shell script");
const POWERSHELL: Kind = Kind::logo("powershell", [84, 145, 255], "PowerShell");
const DOCKER: Kind = Kind::logo("docker", [51, 148, 235], "Docker");
const DATABASE: Kind = Kind::logo("sqlite", [89, 166, 217], "database");

/// The endings, the longer ones first. One without a dot in front is a whole name.
const KINDS: &[(&str, Kind)] = &[
    (
        "project.hor",
        Kind::own(Icon::FILE, Family::Other, "project settings"),
    ),
    (
        ".environment.hor",
        Kind::own(Icon::CLOUD, Family::Weather, "environment"),
    ),
    (
        ".material.hor",
        Kind::own(Icon::LAYERS, Family::Material, "material"),
    ),
    (
        ".garment.hor",
        Kind::own(Icon::PERSON, Family::Material, "garment"),
    ),
    (
        ".outfit.hor",
        Kind::own(Icon::PERSON, Family::Material, "outfit"),
    ),
    (
        ".prefab.hor",
        Kind::own(Icon::PREFAB, Family::Model, "prefab"),
    ),
    (".scene.hor", Kind::own(Icon::SCENE, Family::Scene, "scene")),
    (
        ".layout.hor",
        Kind::own(Icon::LAYOUT, Family::Other, "layout"),
    ),
    (
        ".sheet.hor",
        Kind::own(Icon::SPRITE, Family::Motion, "sprite sheet"),
    ),
    (".tiles.hor", TILE_SET),
    (".hor", Kind::own(Icon::SCRIPT, Family::Script, "script")),
    (".png", IMAGE),
    (".jpg", IMAGE),
    (".jpeg", IMAGE),
    (".ase", IMAGE),
    (".aseprite", IMAGE),
    (".glb", MODEL),
    (".gltf", MODEL),
    (".obj", MODEL),
    (".fbx", MODEL),
    (".ogg", SOUND),
    (".wav", SOUND),
    (".mp3", SOUND),
    (".flac", SOUND),
    (".tmx", TILE_MAP),
    (".ldtk", TILE_MAP),
    (".ttf", FONT),
    (".otf", FONT),
    (".wgsl", Kind::own(Icon::SCRIPT, Family::Material, "shader")),
    (".rs", RUST),
    (".cs", C_SHARP),
    (".csx", C_SHARP),
    (".fs", F_SHARP),
    (".fsx", F_SHARP),
    (".csproj", DOTNET),
    (".fsproj", DOTNET),
    (".vbproj", DOTNET),
    (".sln", DOTNET),
    (".slnx", DOTNET),
    (".py", PYTHON),
    (".pyw", PYTHON),
    (".md", MARKDOWN),
    (".markdown", MARKDOWN),
    (".ts", TYPESCRIPT),
    (".tsx", TYPESCRIPT),
    (".js", JAVASCRIPT),
    (".jsx", JAVASCRIPT),
    (".mjs", JAVASCRIPT),
    (".cjs", JAVASCRIPT),
    (".html", HTML),
    (".htm", HTML),
    (".css", Kind::logo("css", [77, 166, 242], "CSS")),
    (".scss", SASS),
    (".sass", SASS),
    (".yaml", YAML),
    (".yml", YAML),
    (".go", Kind::logo("go", [0, 173, 217], "Go")),
    (".c", Kind::logo("c", [92, 140, 189], "C")),
    (".h", Kind::logo("c", [92, 140, 189], "C header")),
    (".cpp", CPP),
    (".hpp", CPP),
    (".cc", CPP),
    (".cxx", CPP),
    (".java", Kind::logo("java", [230, 115, 51], "Java")),
    (".kt", KOTLIN),
    (".kts", KOTLIN),
    (".php", Kind::logo("php", [128, 140, 204], "PHP")),
    (".rb", Kind::logo("ruby", [217, 64, 64], "Ruby")),
    (".swift", Kind::logo("swift", [242, 115, 64], "Swift")),
    (".lua", Kind::logo("lua", [77, 115, 217], "Lua")),
    (".sh", SHELL),
    (".bash", SHELL),
    (".zsh", SHELL),
    (".ps1", POWERSHELL),
    (".psm1", POWERSHELL),
    (".vue", Kind::logo("vue", [64, 184, 133], "Vue")),
    (".svelte", Kind::logo("svelte", [242, 89, 51], "Svelte")),
    (".dart", Kind::logo("dart", [77, 179, 230], "Dart")),
    (".sql", DATABASE),
    (".sqlite", DATABASE),
    (".db", DATABASE),
    ("dockerfile", DOCKER),
    ("docker-compose.yml", DOCKER),
    ("docker-compose.yaml", DOCKER),
];

/// Whether `text` ends with `ending`, whatever its case.
pub fn ends_with(text: &str, ending: &str) -> bool {
    text.len()
        .checked_sub(ending.len())
        .is_some_and(|at| text.as_bytes()[at..].eq_ignore_ascii_case(ending.as_bytes()))
}

/// The icon of a file or a folder in a list, in the color of its kind.
pub fn sign(canvas: &mut Canvas, theme: &Theme, area: Rect, name: &str, is_folder: bool) {
    if is_folder {
        parts::sign(canvas, area, Icon::FOLDER, icon::USUAL, theme.quiet());
    } else {
        let (kind, _) = kind_of(Path::new(name));
        kind.paint(canvas, area, icon::USUAL, kind.color(theme));
    }
}

/// What the file is, and its name without the ending that says so.
#[must_use]
pub fn kind_of(path: &Path) -> (Kind, &str) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    // A whole name counts before an ending, or a compose file would be nothing but YAML.
    let whole = KINDS
        .iter()
        .find(|(known, _)| !known.starts_with('.') && name.eq_ignore_ascii_case(known));
    let known = whole.or_else(|| {
        KINDS
            .iter()
            .find(|(ending, _)| ending.starts_with('.') && ends_with(name, ending))
    });
    let &(ending, kind) = known.unwrap_or(&("", FILE));
    let short = &name[..name.len() - ending.len()];
    // One that is nothing but its ending keeps it.
    (kind, if short.is_empty() { name } else { short })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_whole_ending_in_any_case() {
        for (file, name, word) in [
            ("levels/Main.scene.hor", "Main", "scene"),
            ("coin.Prefab.HOR", "coin", "prefab"),
            ("project.hor", "project.hor", "project settings"),
            ("evening.environment.hor", "evening", "environment"),
            ("jacket.garment.hor", "jacket", "garment"),
            ("theme.hor", "theme", "script"),
            ("src/main.rs", "main", "Rust"),
            ("docker-compose.yml", "docker-compose.yml", "Docker"),
            ("Dockerfile", "Dockerfile", "Docker"),
            ("ci.yml", "ci", "YAML"),
            ("paint/hills.png", "hills", "image"),
            ("Cargo.toml", "Cargo.toml", "file"),
            (".gitignore", ".gitignore", "file"),
            ("", "", "file"),
        ] {
            let (kind, short) = kind_of(Path::new(file));
            assert_eq!((short, kind.word), (name, word), "{file}");
        }
        assert!(
            kind_of(Path::new("a.scene.hor")).0.is_scene()
                && !kind_of(Path::new("a.hor")).0.is_scene()
        );
    }

    #[test]
    fn every_logo_is_in_the_font() {
        for (ending, kind) in KINDS {
            if let Sign::Logo(name, _) = kind.sign {
                let glyph = devicon_char(name);
                assert!(
                    glyph.is_some_and(|glyph| Font::devicons().has_glyph(glyph)),
                    "{ending}"
                );
            }
        }
    }

    #[test]
    fn no_ending_hides_a_longer_one_behind_it() {
        for (at, (ending, _)) in KINDS.iter().enumerate() {
            let hidden = KINDS[at + 1..].iter().find(|(later, _)| {
                later.starts_with('.') && later != ending && later.ends_with(ending)
            });
            assert_eq!(hidden, None, "{ending} comes first");
        }
    }
}
