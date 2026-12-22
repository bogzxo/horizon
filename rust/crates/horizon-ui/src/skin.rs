pub mod renderer;

mod applier;
mod metrics;
pub mod palette;
pub mod semantic;
pub mod surfaces;

pub use applier::Skin;
pub use metrics::SkinMetrics;
pub use palette::Palette;
pub use renderer::{ResolvedRegion, SkinRenderer, SkinSprite, SkinState, SkinnedSurface};
pub use semantic::{
    SurfaceRequest, canonical_style_name, concentric_radius, has_style, has_style_in, paint_style,
    paint_style_on, paint_surface, paint_surface_with,
};
pub use surfaces::{SurfacePaint, SurfaceState, SurfaceStyles};

use std::collections::{BTreeMap, BTreeSet};

use horizon_core::Color;
use horizon_hidl::Value;

use crate::theme::{
    QUIET_CONTRAST, READABLE_CONTRAST, Theme, ThemeColors, ThemeOverrides, ensure_contrast,
    pick_ink,
};

/// Resolves asset bytes by path/name for skin loading (virtual/pack/file indirection).
pub trait AssetResolver {
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    fn read_text(&self, path: &str) -> Option<String> {
        self.read(path).and_then(|b| String::from_utf8(b).ok())
    }

    /// Optional physical root for integrations that need a native path.
    fn root(&self) -> Option<&std::path::Path> {
        None
    }

    /// The names of the files in `directory` that end in `extension` (`".hor"`), for what a skin finds in a folder
    /// next to its file (its `themes`). A resolver that cannot list a folder says none, and a skin of one file is
    /// all it has.
    fn list(&self, _directory: &str, _extension: &str) -> Vec<String> {
        Vec::new()
    }
}

/// Resolve a skin from the same virtual paths used by a packaged game.
pub struct ContentResolver<'a>(pub &'a dyn horizon_content::ContentSource);
impl AssetResolver for ContentResolver<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        use horizon_content::ReadAll;
        self.0.read_bytes(&normalize_path(path)).ok()
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let pattern = format!("*{extension}");
        self.0
            .enumerate_files(&normalize_path(directory), &pattern, false)
            .into_iter()
            .filter_map(|file| {
                file.rsplit(['/', '\\'])
                    .next()
                    .map(str::to_owned)
                    .filter(|name| name.to_ascii_lowercase().ends_with(extension))
            })
            .collect()
    }
}

/// Reads files of a folder: paths are relative to it, with / or \ between the parts, and cannot leave it.
#[derive(Debug, Clone)]
pub struct FsResolver {
    root: std::path::PathBuf,
}

impl FsResolver {
    pub fn new(root: impl Into<std::path::PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl AssetResolver for FsResolver {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let relative = std::path::Path::new(path);
        // A path that climbs out of the folder, or starts somewhere else, is not one of the skin's.
        let stays_inside = relative.components().all(|part| {
            matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if !stays_inside {
            return None;
        }
        std::fs::read(self.root.join(relative)).ok()
    }

    fn root(&self) -> Option<&std::path::Path> {
        Some(&self.root)
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let relative = std::path::Path::new(directory);
        if !relative.components().all(|part| {
            matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            return Vec::new();
        }
        let Ok(entries) = std::fs::read_dir(self.root.join(relative)) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.to_ascii_lowercase().ends_with(extension))
            .collect()
    }
}

impl<F> AssetResolver for F
where
    F: Fn(&str) -> Option<Vec<u8>>,
{
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        (self)(path)
    }
}

/// A no-op resolver.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullResolver;
impl AssetResolver for NullResolver {
    fn read(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRef {
    pub name: String,
    pub path: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteRef {
    pub name: String,
    pub path: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontRef {
    pub role: String,
    pub path: String,
    pub size: Option<u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkinTokens {
    pub colors: BTreeMap<String, Color>,
    pub styles: BTreeMap<String, Value>,
    pub metrics: BTreeMap<String, f32>,
    pub metric_types: BTreeMap<String, MetricValue>,
}

impl Default for SkinTokens {
    fn default() -> Self {
        Self {
            colors: BTreeMap::new(),
            styles: BTreeMap::new(),
            metrics: BTreeMap::new(),
            metric_types: BTreeMap::new(),
        }
    }
}

impl SkinTokens {
    pub fn color(&self, key: &str) -> Option<Color> {
        self.colors.get(key).copied()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetricValue {
    Number(f32),
    Integer(i32),
    Bool(bool),
    Text(String),
}

/// What a component asks the skin for by name resolves to: the name of a sprite, maybe tinted, maybe written on in a
/// colour of its own. In a skin script it is the name of a sprite or `{ sprite: "bar_fill", tint: vec(..), text_color: vec(..) }`.
#[derive(Debug, Clone, PartialEq)]
pub struct SkinRegion {
    pub sprite: String,
    pub tint: Option<Color>,
    pub text_color: Option<Color>,
}

/// Parsed UI skin pack (semantic palette/style/theme tokens + asset refs).
#[derive(Debug, Clone, PartialEq)]
pub struct SkinPack {
    pub name: Option<String>,
    /// The theme of the art (`blue`, `green`, a layer of the Aseprite files), the one named by `theme` in the script.
    pub theme_name: Option<String>,
    pub base: Option<String>,
    pub tokens: SkinTokens,
    pub icons: Vec<IconRef>,
    /// How many pixels of art make a line of text, for the icons that say so (`height`).
    pub icon_heights: BTreeMap<String, f32>,
    pub sprites: Vec<SpriteRef>,
    pub fonts: Vec<FontRef>,
    pub aliases: BTreeMap<String, String>,
    pub overrides: ThemeOverrides,
    /// The sprite sheet script of the skin (`sprites: "sprites.hor"`), as a path the resolver reads.
    pub sheet: Option<String>,
    /// How many pixels every pixel of art is drawn as (`art_scale`), 0 when the skin does not say.
    pub art_scale: f32,
    /// The size of text in the skin's own terms (`text_scale`), 0 when the skin does not say.
    pub text_scale: f32,
    /// The sprites components ask for by another name than their own, and what they are drawn with.
    pub regions: BTreeMap<String, SkinRegion>,
    /// The sizes, spacings and palettes of code the skin says (`row_height`, `corner_radius`, `syntax`, ...).
    pub metrics: SkinMetrics,
    /// What each theme says differently from the rest of the skin, by theme name, as written.
    pub themes: BTreeMap<String, Value>,
    pub raw: Value,
}

impl Default for SkinPack {
    fn default() -> Self {
        Self {
            name: None,
            theme_name: None,
            base: None,
            tokens: SkinTokens::default(),
            icons: Vec::new(),
            icon_heights: BTreeMap::new(),
            sprites: Vec::new(),
            fonts: Vec::new(),
            aliases: BTreeMap::new(),
            overrides: ThemeOverrides::default(),
            sheet: None,
            art_scale: 0.0,
            text_scale: 0.0,
            regions: BTreeMap::new(),
            metrics: SkinMetrics::default(),
            themes: BTreeMap::new(),
            raw: Value::Null,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkinLoadError {
    pub message: String,
}
impl SkinLoadError {
    fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}
impl std::fmt::Display for SkinLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for SkinLoadError {}

impl SkinPack {
    /// Runs a skin script and reads the pack it makes. A skin is a program (`func dark_buttons()`, loops, `let slate = ..`),
    /// and the pack is the `skin` it leaves behind. A source that is only an object, a document, reads as the pack itself.
    /// Includes need [`from_hidl_at`](Self::from_hidl_at), since there is nowhere to read them from here.
    pub fn from_hidl(source: &str) -> Result<Self, SkinLoadError> {
        Self::from_hidl_at(source, "", &NullResolver)
    }

    /// Runs the script of the skin at `path`, whose includes are read through `resolver` relative to it.
    /// The host has nothing to call, a skin that calls `compositor.*` or another native fails with its name.
    pub fn from_hidl_at(
        source: &str,
        path: &str,
        resolver: &impl AssetResolver,
    ) -> Result<Self, SkinLoadError> {
        let run = horizon_hidl::run_with_host_and_resolver(
            source,
            |name, _args| Err(format!("a skin cannot call {name}")),
            |include| {
                resolver
                    .read_text(&resolve_ref_path(path, include))
                    .ok_or_else(|| format!("include not found: {include}"))
            },
        );
        match run {
            Ok(globals) if globals.iter().any(|(name, _)| name == "skin") => {
                Self::from_value(Value::Object(globals))
            }
            // A document of one object and nothing run: the pack is the object.
            Ok(_) => match horizon_hidl::parse(source) {
                Ok(value) => Self::from_value(value),
                Err(error) => Err(SkinLoadError::new(format!(
                    "{}: the script made no 'skin' ({error})",
                    display_path(path)
                ))),
            },
            Err(error) => match horizon_hidl::parse(source) {
                Ok(value) => Self::from_value(value),
                Err(_) => Err(SkinLoadError::new(format!(
                    "{}: {error}",
                    display_path(path)
                ))),
            },
        }
    }

    /// Parse from caller-provided bytes (UTF-8 HIDL).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SkinLoadError> {
        let src = std::str::from_utf8(bytes).map_err(|e| SkinLoadError::new(e.to_string()))?;
        Self::from_hidl(src)
    }

    /// Load from a virtual path through a resolver (no working-directory assumptions), in the theme the skin names.
    pub fn load(path: &str, resolver: &impl AssetResolver) -> Result<Self, SkinLoadError> {
        Self::load_themed(path, resolver, None)
    }

    /// Load from a virtual path in the theme `theme` of the art (the skin's own `theme` when `None`): what the
    /// theme says in the skin's `themes` is laid over everything else the skin, and the skins it inherits, say.
    pub fn load_themed(
        path: &str,
        resolver: &impl AssetResolver,
        theme: Option<&str>,
    ) -> Result<Self, SkinLoadError> {
        let mut skin = Self::load_with_inheritance(path, resolver, &mut BTreeSet::new(), 0)?;
        skin.validate_theme_bases()?;
        skin.select_theme(theme)?;
        Ok(skin)
    }

    fn validate_theme_bases(&self) -> Result<(), SkinLoadError> {
        for (name, value) in &self.themes {
            let Some(entries) = value.as_object() else {
                continue;
            };
            if let Some(base) = get_string(entries, "base") {
                if !self.themes.contains_key(&base) {
                    return Err(SkinLoadError::new(format!(
                        "the theme '{name}' is based on '{base}', which the skin hasn't got."
                    )));
                }
            }
        }
        Ok(())
    }

    /// The art layer/theme name to look up in the sprite sheet: the selected theme's explicit `art`
    /// field when it has one, otherwise its own name (matching C# `UITheme.Art`).
    pub(crate) fn art_theme(&self) -> Option<&str> {
        let name = self.theme_name.as_deref()?;
        self.themes
            .get(name)
            .and_then(Value::as_object)
            .and_then(|entries| entries.iter().find(|(k, _)| k == "art"))
            .and_then(|(_, v)| v.as_str())
            .or(Some(name))
    }

    /// Switches to the theme `theme` (the skin's own when `None`), laying what the skin's `themes` says about it
    /// over the pack. A theme the skin does not list is the art's alone, the colours of the skin stay as they are.
    pub fn select_theme(&mut self, theme: Option<&str>) -> Result<(), SkinLoadError> {
        let wanted = theme.map(str::to_owned).or_else(|| self.theme_name.clone());
        let Some(wanted) = wanted else {
            return Ok(());
        };
        if !self.themes.contains_key(&wanted) && (theme.is_some() || !self.themes.is_empty()) {
            let names: Vec<&str> = self.theme_names().collect();
            return Err(SkinLoadError::new(format!(
                "The skin has no theme called '{wanted}'. It has: {}.",
                names.join(", ")
            )));
        }
        // The chain from the theme back to the skin, laid on the other way round so the theme has the last word.
        let mut chain: Vec<String> = Vec::new();
        let mut at = Some(wanted.clone());
        while let Some(name) = at {
            if chain.contains(&name) {
                return Err(SkinLoadError::new(format!(
                    "the theme '{wanted}' is based on itself, round through {}.",
                    chain.join(", ")
                )));
            }
            let entries = self
                .themes
                .get(&name)
                .and_then(Value::as_object)
                .map(<[(String, Value)]>::to_vec);
            at = entries
                .as_deref()
                .and_then(|entries| get_string(entries, "base"));
            if let (Some(base), Some(_)) = (&at, &entries) {
                if !self.themes.contains_key(base) {
                    return Err(SkinLoadError::new(format!(
                        "the theme '{name}' is based on '{base}', which the skin hasn't got."
                    )));
                }
            }
            chain.push(name);
        }
        for name in chain.iter().rev() {
            if let Some(Value::Object(entries)) = self.themes.get(name).cloned() {
                // A theme's title, base and art are the theme's, not the skin's.
                let entries: Vec<(String, Value)> = entries
                    .into_iter()
                    .filter(|(key, _)| key != "title" && key != "base" && key != "art")
                    .collect();
                // A theme that writes a colour others are worked out of has them worked out again, whatever the skin wrote.
                let written = written_colors(&entries);
                palette::forget_derived(&mut self.tokens.colors, &written);
                clear_override_keys(&mut self.overrides, &written);
                self.absorb(&entries)?;
            }
        }
        self.theme_name = Some(wanted);
        Ok(())
    }

    /// The icon a text says is the one the set `set` has another for that name, else the name itself, and so is every
    /// name in a set the skin does not have (C# `ResolveIcon`).
    pub fn resolve_icon<'a>(&'a self, name: &'a str, set: &str) -> &'a str {
        if set.is_empty() {
            return name;
        }
        self.metrics
            .icon_sets
            .get(set)
            .and_then(|names| names.get(name))
            .map_or(name, String::as_str)
    }

    /// The names of the sets of icons the skin has.
    pub fn icon_set_names(&self) -> impl Iterator<Item = &str> {
        self.metrics.icon_sets.keys().map(String::as_str)
    }

    /// Every how many seconds an icon that animates plays, at least, 3 unless the skin says (`icon_blink`).
    pub fn icon_blink(&self) -> f32 {
        self.metrics.icon_blink.unwrap_or(3.0)
    }

    /// How much bigger than a line of text icons are drawn, 1 unless the skin says (`icon_scale`).
    pub fn icon_scale(&self) -> f32 {
        self.metrics
            .icon_scale
            .filter(|scale| *scale > 0.0)
            .unwrap_or(1.0)
    }

    /// The names of the themes the skin lists.
    pub fn theme_names(&self) -> impl Iterator<Item = &str> {
        self.themes.keys().map(String::as_str)
    }

    /// The names of the themes with the one the skin comes up in first and the rest by name, which is the order an
    /// options screen lists them in. C# lists the themes the skin file says before the ones of its folder, an order
    /// a map of themes does not keep.
    #[must_use]
    pub fn theme_names_usual_first(&self) -> Vec<&str> {
        let usual = self
            .theme_name
            .as_deref()
            .filter(|name| self.themes.contains_key(*name));
        usual
            .into_iter()
            .chain(self.theme_names().filter(|name| Some(*name) != usual))
            .collect()
    }

    fn load_with_inheritance(
        path: &str,
        resolver: &impl AssetResolver,
        stack: &mut BTreeSet<String>,
        depth: usize,
    ) -> Result<Self, SkinLoadError> {
        if depth > MAX_INHERITANCE {
            return Err(SkinLoadError::new(format!(
                "skin inheritance depth exceeded for '{path}'"
            )));
        }
        if !stack.insert(path.to_string()) {
            return Err(SkinLoadError::new(format!(
                "skin inheritance cycle detected at '{path}'"
            )));
        }
        let src = resolver
            .read_text(path)
            .ok_or_else(|| SkinLoadError::new(format!("skin asset not found: {path}")))?;
        let mut skin = Self::from_hidl_at(&src, path, resolver)?;
        skin.read_theme_folder(path, resolver)?;
        // What the skin says it reads is relative to the skin, so it is made a path of the resolver now.
        skin.sheet = skin
            .sheet
            .take()
            .map(|sheet| resolve_ref_path(path, &sheet));
        if let Some(base) = skin.base.clone() {
            let base_path = resolve_ref_path(path, &base);
            let base_skin = Self::load_with_inheritance(&base_path, resolver, stack, depth + 1)?;
            skin = base_skin.merged_with(skin);
        }
        skin.resolve_asset_refs(resolver)?;
        stack.remove(path);
        Ok(skin)
    }

    /// Parse from an evaluated HIDL value (object/document root).
    pub fn from_value(value: Value) -> Result<Self, SkinLoadError> {
        let root = select_skin_root(&value);
        let mut skin = SkinPack {
            raw: root.clone(),
            ..Default::default()
        };
        let Some(entries) = root.as_object() else {
            return Ok(skin);
        };
        skin.absorb(entries)?;
        skin.overrides = parse_overrides(entries, &skin.tokens.colors);
        Ok(skin)
    }

    /// Reads what a skin script says, the skin itself or one of its themes: what is said now replaces what was
    /// said before under the same name.
    fn absorb(&mut self, entries: &[(String, Value)]) -> Result<(), SkinLoadError> {
        if let Some(name) = get_string(entries, "name").or_else(|| get_string(entries, "title")) {
            self.name = Some(name);
        }
        if let Some(theme) = get_string(entries, "theme").or_else(|| get_string(entries, "mode")) {
            self.theme_name = Some(theme);
        }
        if let Some(base) = get_string(entries, "base")
            .or_else(|| get_string(entries, "inherit"))
            .or_else(|| get_string(entries, "extends"))
        {
            self.base = Some(base);
        }

        if let Some(v) = get(entries, "colors").or_else(|| get(entries, "palette")) {
            collect_colors(v, &mut self.tokens.colors);
        }
        for key in [
            "background",
            "surface",
            "elevated",
            "border",
            "text",
            "muted",
            "accent",
            "on_accent",
            "danger",
            "success",
            "warning",
            "info",
            "hover",
            "selection",
            "panel",
            "field",
            "control",
        ] {
            if let Some(v) = get(entries, key) {
                if let Some(c) = parse_color(v) {
                    self.tokens.colors.insert(key.to_string(), c);
                }
            }
        }

        // The rest is what a script says as it goes: colours as `text_color: vec(..)`, numbers, flags, sizes.
        for (key, value) in entries {
            if RESERVED_KEYS.contains(&key.as_str()) {
                continue;
            }
            match value {
                // `disabled_tint` is the one colour of the palette that does not end in `_color` (`UIPalette.Keys`).
                Value::Vector(_) if key.ends_with("_color") || key == "disabled_tint" => {
                    if let Some(color) = parse_color(value) {
                        self.tokens.colors.insert(key.clone(), color);
                    }
                }
                Value::Vector(_) => {
                    self.tokens.styles.insert(key.clone(), value.clone());
                }
                Value::Number(_) | Value::Bool(_) => {
                    collect_metric(&mut self.tokens, key, value);
                }
                // `accent_color: "system"` is the accent the system has (`UIPalette.SystemAccent`), the system's own
                // blue until a program that knows better puts the accent on the appearance of the UI.
                Value::String(text) if key == "accent_color" && text == "system" => {
                    self.tokens
                        .colors
                        .insert(key.clone(), Color::rgba(0.0, 0.478, 1.0, 1.0));
                }
                Value::String(_) if key.ends_with("_color") || key == "disabled_tint" => {
                    if let Some(color) = parse_color(value) {
                        self.tokens.colors.insert(key.clone(), color);
                    } else {
                        collect_metric(&mut self.tokens, key, value);
                    }
                }
                Value::String(_) => collect_metric(&mut self.tokens, key, value),
                _ => {}
            }
        }
        if let Some(scale) = get(entries, "art_scale").and_then(Value::as_f64) {
            self.art_scale = scale.max(0.0) as f32;
        }
        if let Some(scale) = get(entries, "text_scale").and_then(Value::as_f64) {
            self.text_scale = scale.max(0.0) as f32;
        }

        if let Some(v) = get(entries, "styles").or_else(|| get(entries, "tokens")) {
            if let Some(obj) = v.as_object() {
                for (k, vv) in obj {
                    self.tokens.styles.insert(k.clone(), vv.clone());
                    collect_metric(&mut self.tokens, k, vv);
                }
            }
        }
        if let Some(v) = get(entries, "metrics") {
            if let Some(obj) = v.as_object() {
                for (k, vv) in obj {
                    collect_metric(&mut self.tokens, k, vv);
                }
            }
        }

        self.metrics.absorb(entries)?;
        if let Some(scale) = self.metrics.body_scale {
            self.text_scale = scale.max(0.0);
        }
        self.collect_icons(entries);
        match get(entries, "sprites") {
            // `sprites: "sprites.hor"` names the script that says where the art is.
            Some(Value::String(sheet)) => self.sheet = Some(sheet.clone()),
            _ => {
                let mut found = Vec::new();
                collect_asset_refs(entries, "sprites", &mut found, |name, path| SpriteRef {
                    name,
                    path,
                });
                for sprite in found {
                    upsert(&mut self.sprites, sprite, |s| s.name.clone());
                }
            }
        }
        collect_font_refs(entries, &mut self.fonts);
        collect_aliases(entries, &mut self.aliases);
        if let Some(regions_val) = get(entries, "regions") {
            let Some(regions) = regions_val.as_object() else {
                return Err(SkinLoadError::new("regions has to be an object."));
            };
            for (name, value) in regions {
                match parse_region(value) {
                    Some(region) => {
                        self.regions.insert(name.clone(), region);
                    }
                    None => {
                        return Err(SkinLoadError::new(format!(
                            "region '{name}' must be the name of a sprite or an object with a sprite"
                        )));
                    }
                }
            }
        }
        if let Some(themes_val) = get(entries, "themes") {
            let Some(themes) = themes_val.as_object() else {
                return Err(SkinLoadError::new(
                    "themes has to be an object, a theme under every name.",
                ));
            };
            for (name, value) in themes {
                let Some(said) = value.as_object() else {
                    return Err(SkinLoadError::new(format!(
                        "theme '{name}' must be an object of what it does differently"
                    )));
                };
                check_theme(name, said, &format!("themes.{name}"))?;
                let merged = merge_objects(self.themes.get(name), said);
                self.themes.insert(name.clone(), merged);
            }
        }
        if let Some(block) = get(entries, "overrides").and_then(Value::as_object) {
            let said = parse_overrides(block, &self.tokens.colors);
            merge_overrides(&mut self.overrides, said);
        }
        Ok(())
    }

    fn collect_icons(&mut self, entries: &[(String, Value)]) {
        let Some(icons) = get(entries, "icons") else {
            return;
        };
        let Value::Object(obj) = icons else {
            let mut found = Vec::new();
            collect_asset_refs(entries, "icons", &mut found, |name, path| IconRef {
                name,
                path,
            });
            for icon in found {
                upsert(&mut self.icons, icon, |i| i.name.clone());
            }
            return;
        };
        for (name, value) in obj {
            // An icon is the name of a sprite, or an object saying which sprite and how tall its art is a line of text.
            let sprite = match value {
                Value::String(sprite) => Some(sprite.clone()),
                Value::Object(fields) => get_string(fields, "sprite")
                    .or_else(|| get_string(fields, "path"))
                    .or_else(|| get_string(fields, "file"))
                    .or_else(|| get_string(fields, "src")),
                _ => None,
            };
            let Some(path) = sprite else {
                continue;
            };
            if let Value::Object(fields) = value {
                if let Some(height) = get(fields, "height").and_then(Value::as_f64) {
                    self.icon_heights.insert(name.clone(), height as f32);
                }
            }
            upsert(
                &mut self.icons,
                IconRef {
                    name: name.clone(),
                    path,
                },
                |i| i.name.clone(),
            );
        }
    }

    fn merged_with(mut self, child: SkinPack) -> SkinPack {
        if child.name.is_some() {
            self.name = child.name;
        }
        if child.theme_name.is_some() {
            self.theme_name = child.theme_name;
        }
        self.base = child.base.or(self.base);
        for (k, v) in child.tokens.colors {
            self.tokens.colors.insert(k, v);
        }
        for (k, v) in child.tokens.styles {
            self.tokens.styles.insert(k, v);
        }
        for (k, v) in child.tokens.metrics {
            self.tokens.metrics.insert(k, v);
        }
        for (k, v) in child.tokens.metric_types {
            self.tokens.metric_types.insert(k, v);
        }
        merge_refs(
            &mut self.icons,
            child.icons,
            |i| i.name.clone(),
            |i, n| i.path = n.path,
        );
        merge_refs(
            &mut self.sprites,
            child.sprites,
            |i| i.name.clone(),
            |i, n| i.path = n.path,
        );
        merge_refs(
            &mut self.fonts,
            child.fonts,
            |i| i.role.clone(),
            |i, n| {
                i.path = n.path;
                i.size = n.size.or(i.size);
            },
        );
        for (k, v) in child.aliases {
            self.aliases.insert(k, v);
        }
        for (k, v) in child.icon_heights {
            self.icon_heights.insert(k, v);
        }
        if child.sheet.is_some() {
            self.sheet = child.sheet;
        }
        if child.art_scale > 0.0 {
            self.art_scale = child.art_scale;
        }
        if child.text_scale > 0.0 {
            self.text_scale = child.text_scale;
        }
        for (k, v) in child.regions {
            self.regions.insert(k, v);
        }
        self.metrics = std::mem::take(&mut self.metrics).merged_with(child.metrics);
        // The themes of the file that said them last, as in C#: a skin that says its own has not got the ones it
        // inherits.
        if !child.themes.is_empty() {
            self.themes = child.themes;
        }
        let mut merged = self.overrides;
        merge_overrides(&mut merged, child.overrides);
        self.overrides = merged;
        self.raw = child.raw;
        self
    }

    /// The themes in the `themes` folder next to a skin file, one file each (`themes/green.hor` declares an object
    /// called `theme`), by the order of their names. A theme is in the skin's file or in the folder, not both.
    fn read_theme_folder(
        &mut self,
        path: &str,
        resolver: &impl AssetResolver,
    ) -> Result<(), SkinLoadError> {
        let directory = resolve_ref_path(path, THEME_FOLDER);
        let mut files = resolver.list(&directory, ".hor");
        files.sort_by_key(|name| name.to_ascii_lowercase());
        for file in files {
            let name = file[..file.len() - ".hor".len()].to_owned();
            if self.themes.contains_key(&name) {
                return Err(SkinLoadError::new(format!(
                    "the theme '{name}' is both in the skin file and in {THEME_FOLDER}/{name}.hor, it can only be one of them."
                )));
            }
            let theme_path = format!("{directory}/{file}");
            let source = resolver
                .read_text(&theme_path)
                .ok_or_else(|| SkinLoadError::new(format!("{theme_path} can't be read.")))?;
            let globals = horizon_hidl::run_with_host_and_resolver(
                &source,
                |name, _args| Err(format!("a theme cannot call {name}")),
                |include| {
                    resolver
                        .read_text(&resolve_ref_path(&theme_path, include))
                        .ok_or_else(|| format!("include not found: {include}"))
                },
            )
            .map_err(|error| SkinLoadError::new(format!("'{theme_path}': {error}")))?;
            let Some((_, Value::Object(said))) = globals.iter().find(|(key, _)| key == "theme")
            else {
                return Err(SkinLoadError::new(format!(
                    "'{theme_path}' has to declare an object called 'theme'."
                )));
            };
            check_theme(&name, said, &format!("{THEME_FOLDER}/{file}"))?;
            self.themes.insert(name, Value::Object(said.clone()));
        }
        Ok(())
    }

    fn resolve_asset_refs(&mut self, resolver: &impl AssetResolver) -> Result<(), SkinLoadError> {
        // Resolve aliases to concrete refs and validate known references.
        let mut sheet_sprites: Option<BTreeSet<String>> = None;
        let mut alias_targets: BTreeSet<String> = BTreeSet::new();
        for (alias, target) in &self.aliases {
            if alias == target {
                return Err(SkinLoadError::new(format!(
                    "icon alias cycle: {alias} -> {target}"
                )));
            }
            alias_targets.insert(target.clone());
            // if alias points to an icon, inline sprite, region, chained alias, sheet sprite, or asset path, accept it.
            let mut exists = self.icons.iter().any(|i| &i.name == target)
                || self.sprites.iter().any(|s| &s.name == target)
                || self.regions.contains_key(target)
                || self.aliases.contains_key(target)
                || resolver.read(target).is_some();
            if !exists {
                if let Some(sheet_path) = self.sheet.as_deref() {
                    let sprites = sheet_sprites.get_or_insert_with(|| {
                        horizon_atlas::SpriteSheetDefinition::open_with_bytes(sheet_path, |path| {
                            resolver
                                .read(&normalize_path(path))
                                .ok_or_else(|| format!("missing sheet dependency {path}"))
                        })
                        .map(|sheet| sheet.sprites.into_keys().collect())
                        .unwrap_or_default()
                    });
                    exists = sprites.contains(target);
                }
            }
            if !exists {
                return Err(SkinLoadError::new(format!(
                    "unknown alias target '{target}' for '{alias}'"
                )));
            }
        }
        // Validate icon/sprite/font resource references when they look like paths.
        for icon in &self.icons {
            if looks_like_path(&icon.path) && resolver.read(&icon.path).is_none() {
                return Err(SkinLoadError::new(format!(
                    "missing icon resource '{}': {}",
                    icon.name, icon.path
                )));
            }
        }
        for sprite in &self.sprites {
            if looks_like_path(&sprite.path) && resolver.read(&sprite.path).is_none() {
                return Err(SkinLoadError::new(format!(
                    "missing sprite resource '{}': {}",
                    sprite.name, sprite.path
                )));
            }
        }
        // Alias cycles across chains (a->b->c->a)
        for start in self.aliases.keys() {
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut cur = start.clone();
            while let Some(next) = self.aliases.get(&cur) {
                if !seen.insert(cur.clone()) || seen.contains(next) && next == start {
                    return Err(SkinLoadError::new(format!(
                        "icon alias cycle involving '{start}'"
                    )));
                }
                if !self.aliases.contains_key(next) {
                    break;
                }
                cur = next.clone();
            }
        }
        let _ = alias_targets;
        Ok(())
    }

    /// Apply this skin pack to a base theme, using existing theme helpers and contrast fallbacks.
    pub fn apply_to_theme(&self, base: &Theme) -> Theme {
        let mut out = *base;
        let mut written = self.tokens.colors.clone();
        let skinned = !palette::given_keys(&written).is_empty();
        // What a person chose over the skin is what the colours made of the skin's are worked out from.
        if skinned {
            self.overrides.write_into(&mut written);
        }
        let c = &written;
        // What the skin wrote, and the colours worked out of it as C# `UIPalette.Derive` does, over the theme it is put on.
        let palette = Palette::from_colors(base, c);
        out.background = palette.field;
        out.surface = palette.panel;
        out.elevated = palette.control;
        out.border = palette.border;
        out.text = palette.text;
        out.muted = palette.dim_text;
        out.accent = palette.accent;
        out.danger = palette.error;
        out.success = palette.success;
        out.hover = palette.hover;
        out.selection = palette.selection;
        if let Some(v) = c.get("on_accent") {
            out.on_accent = *v;
        }
        self.overrides.apply_to(&mut out);
        let font_size = self
            .fonts
            .iter()
            .find(|font| font.role == "default")
            .and_then(|font| font.size)
            .filter(|size| *size > 0)
            .map(f32::from);
        out.metrics = self
            .metrics
            .to_theme(out.metrics, self.text_scale, font_size);
        // The colours the theme has no field for travel with it, only for a skin that wrote colours: another is as it was.
        if skinned {
            out.metrics.colors = ThemeColors {
                control_text: Some(palette.control_text),
                bar_text: Some(palette.bar_text),
                text_shadow: Some(palette.text_shadow),
                highlight: Some(palette.highlight),
                disabled_tint: Some(palette.disabled_tint),
                icon_label: Some(palette.icon_label),
                track: Some(palette.track),
                link: Some(palette.link),
                warning: Some(palette.warning),
                info: Some(palette.info),
            };
        }

        let bg = out.surface;
        out.text = ensure_contrast(out.text, bg, READABLE_CONTRAST);
        out.muted = ensure_contrast(out.muted, bg, QUIET_CONTRAST);
        out.accent = ensure_contrast(out.accent, bg, QUIET_CONTRAST);
        out.danger = ensure_contrast(out.danger, bg, QUIET_CONTRAST);
        out.success = ensure_contrast(out.success, bg, QUIET_CONTRAST);
        // Match C# `UIPalette.OnAccent` when the skin did not explicitly set `on_accent`:
        // pick whichever of `bar_text` and `text` contrasts more, falling back to `panel` only
        // when neither reaches 4.5:1 and `panel` beats `best` (never injecting an unrelated ink).
        if let Some(explicit) = c.get("on_accent").or(self.overrides.on_accent.as_ref()) {
            out.on_accent = *explicit;
        } else if skinned {
            out.on_accent = Palette {
                accent: out.accent,
                panel: out.surface,
                text: out.text,
                bar_text: palette.bar_text,
                ..palette
            }
            .on_accent();
        } else if crate::theme::contrast_ratio(out.on_accent, out.accent) < READABLE_CONTRAST {
            out.on_accent = out.on_accent_for();
        }
        if out.selection.a <= 0.001 {
            out.selection = out.accent.with_alpha(0.28);
        }
        if out.hover.a <= 0.001 {
            out.hover = if out.is_dark() {
                Color::rgba8(255, 255, 255, 20)
            } else {
                Color::rgba8(20, 24, 32, 16)
            };
        }
        if out.border.a <= 0.001 {
            out.border = if out.is_dark() {
                Color::rgba8(255, 255, 255, 28)
            } else {
                Color::rgba8(20, 24, 32, 30)
            };
        }
        let _ = out.link();
        let _ = pick_ink(out.accent);
        out
    }

    /// Every colour the skin draws with, the ones it did not write worked out of the ones it did, over `base`.
    #[must_use]
    pub fn palette(&self, base: &Theme) -> Palette {
        Palette::from_colors(base, &self.tokens.colors)
    }

    pub fn resolve_theme(&self) -> Theme {
        // A skin that names no light or dark is as light as its panels are.
        let named_light = self
            .theme_name
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case("light"));
        let panel_light = self
            .tokens
            .colors
            .get("panel_color")
            .or_else(|| self.tokens.colors.get("surface"))
            .is_some_and(|c| crate::theme::relative_luminance(*c) > 0.5);
        let base = if named_light || panel_light {
            Theme::light()
        } else {
            Theme::dark()
        };
        self.apply_to_theme(&base)
    }
}

/// The colours of the palette a script writes, by their keys, as top-level `*_color` keys or in a `colors` object.
fn clear_override_keys(overrides: &mut ThemeOverrides, written: &BTreeSet<&'static str>) {
    let clears = |key: &str| {
        written.contains(key)
            || written
                .iter()
                .any(|w| palette::derived_from(w).contains(&key))
    };
    if clears("background") {
        overrides.background = None;
    }
    if clears("surface") || clears("panel_color") {
        overrides.surface = None;
    }
    if clears("control_color") {
        overrides.elevated = None;
    }
    if clears("border_color") {
        overrides.border = None;
    }
    if clears("text_color") {
        overrides.text = None;
    }
    if clears("dim_text_color") {
        overrides.muted = None;
    }
    if clears("accent_color") {
        overrides.accent = None;
    }
    if clears("error_color") {
        overrides.danger = None;
    }
    if clears("success_color") {
        overrides.success = None;
    }
    if clears("hover_color") {
        overrides.hover = None;
    }
    if clears("selection_color") {
        overrides.selection = None;
    }
}

fn written_colors(entries: &[(String, Value)]) -> BTreeSet<&'static str> {
    let mut written = BTreeSet::new();
    for (key, value) in entries {
        if let Some(found) = palette::key_of(key) {
            written.insert(found);
        }
        if key == "colors" || key == "palette" {
            if let Some(inner) = value.as_object() {
                written.extend(inner.iter().filter_map(|(name, _)| palette::key_of(name)));
            }
        }
    }
    written
}

fn merge_refs<T>(
    base: &mut Vec<T>,
    child: Vec<T>,
    key: impl Fn(&T) -> String,
    apply: impl Fn(&mut T, T),
) {
    for item in child {
        let k = key(&item);
        if let Some(existing) = base.iter_mut().find(|b| key(b) == k) {
            apply(existing, item);
        } else {
            base.push(item);
        }
    }
}
fn merge_overrides(base: &mut ThemeOverrides, child: ThemeOverrides) {
    if child.background.is_some() {
        base.background = child.background;
    }
    if child.surface.is_some() {
        base.surface = child.surface;
    }
    if child.elevated.is_some() {
        base.elevated = child.elevated;
    }
    if child.border.is_some() {
        base.border = child.border;
    }
    if child.text.is_some() {
        base.text = child.text;
    }
    if child.muted.is_some() {
        base.muted = child.muted;
    }
    if child.accent.is_some() {
        base.accent = child.accent;
    }
    if child.on_accent.is_some() {
        base.on_accent = child.on_accent;
    }
    if child.danger.is_some() {
        base.danger = child.danger;
    }
    if child.success.is_some() {
        base.success = child.success;
    }
    if child.hover.is_some() {
        base.hover = child.hover;
    }
    if child.selection.is_some() {
        base.selection = child.selection;
    }
}

fn resolve_ref_path(base_path: &str, reference: &str) -> String {
    if reference.starts_with("Assets/") || reference.starts_with("Assets\\") {
        return normalize_path(reference);
    }
    if reference.contains(':') || reference.starts_with('/') || reference.starts_with('\\') {
        return reference.to_string();
    }
    // No working-dir assumptions: resolve relative to the skin's own virtual path.
    let base = base_path.replace('\\', "/");
    match base.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => normalize_path(&format!("{dir}/{reference}")),
        _ => normalize_path(reference),
    }
}

/// A path with its `.` and `..` taken out and `/` between its parts, which is what a resolver is asked for.
/// A `..` that has nothing to climb out of is kept, for the resolver to refuse.
pub(crate) fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}
fn looks_like_path(s: &str) -> bool {
    s.contains('/') || s.contains('\\') || s.contains('.') && !s.starts_with('#')
}

fn select_skin_root(value: &Value) -> &Value {
    match value {
        Value::Object(entries) => {
            if let Some((_, v)) = entries.iter().find(|(k, _)| k == "skin") {
                return v;
            }
            value
        }
        _ => value,
    }
}
fn get<'a>(entries: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}
fn get_string(entries: &[(String, Value)], key: &str) -> Option<String> {
    get(entries, key).and_then(|v| v.as_str().map(|s| s.to_string()))
}

fn collect_metric(tokens: &mut SkinTokens, key: &str, v: &Value) {
    match v {
        Value::Number(n) => {
            tokens.metrics.insert(key.to_string(), *n as f32);
            let iv = *n as i32;
            if (*n - iv as f64).abs() < f64::EPSILON {
                tokens
                    .metric_types
                    .insert(key.to_string(), MetricValue::Integer(iv));
            } else {
                tokens
                    .metric_types
                    .insert(key.to_string(), MetricValue::Number(*n as f32));
            }
        }
        Value::Bool(b) => {
            tokens
                .metric_types
                .insert(key.to_string(), MetricValue::Bool(*b));
            tokens
                .metrics
                .insert(key.to_string(), if *b { 1.0 } else { 0.0 });
        }
        Value::String(s) => {
            tokens
                .metric_types
                .insert(key.to_string(), MetricValue::Text(s.clone()));
        }
        _ => {}
    }
}

fn collect_colors(value: &Value, out: &mut BTreeMap<String, Color>) {
    match value {
        Value::Object(entries) => {
            for (k, v) in entries {
                if let Some(c) = parse_color(v) {
                    out.insert(k.clone(), c);
                } else {
                    collect_colors(v, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_colors(item, out);
            }
        }
        _ => {}
    }
}

fn collect_asset_refs<T>(
    entries: &[(String, Value)],
    key: &str,
    out: &mut Vec<T>,
    mk: impl Fn(String, String) -> T,
) {
    let Some(v) = get(entries, key) else {
        return;
    };
    match v {
        Value::Object(obj) => {
            for (name, vv) in obj {
                if let Some(path) = vv.as_str() {
                    out.push(mk(name.clone(), path.to_string()));
                } else if let Some(path) = vv
                    .get("path")
                    .and_then(|x| x.as_str())
                    .or_else(|| vv.get("file").and_then(|x| x.as_str()))
                    .or_else(|| vv.get("src").and_then(|x| x.as_str()))
                {
                    out.push(mk(name.clone(), path.to_string()));
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                match item {
                    Value::String(path) => out.push(mk(path.clone(), path.clone())),
                    Value::Object(obj) => {
                        let name = obj
                            .iter()
                            .find(|(k, _)| k == "name" || k == "id")
                            .and_then(|(_, v)| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let path = obj
                            .iter()
                            .find(|(k, _)| k == "path" || k == "file" || k == "src" || k == "icon")
                            .and_then(|(_, v)| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !path.is_empty() {
                            let n = if name.is_empty() { path.clone() } else { name };
                            out.push(mk(n, path));
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::String(path) => out.push(mk(path.clone(), path.clone())),
        _ => {}
    }
}

fn collect_font_refs(entries: &[(String, Value)], out: &mut Vec<FontRef>) {
    let Some(v) = get(entries, "fonts").or_else(|| get(entries, "font")) else {
        return;
    };
    match v {
        Value::Object(obj) => {
            let is_single = obj.iter().any(|(k, _)| k == "path" || k == "file");
            if is_single {
                let path = obj
                    .iter()
                    .find(|(k, _)| k == "path" || k == "file")
                    .and_then(|(_, v)| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !path.is_empty() {
                    let size = obj
                        .iter()
                        .find(|(k, _)| k == "size")
                        .and_then(|(_, v)| v.as_f64())
                        .map(|n| n as u16);
                    out.push(FontRef {
                        role: "default".to_string(),
                        path,
                        size,
                    });
                }
            } else {
                for (role, vv) in obj {
                    match vv {
                        Value::String(path) => out.push(FontRef {
                            role: role.clone(),
                            path: path.clone(),
                            size: None,
                        }),
                        Value::Object(f) => {
                            let path = f
                                .iter()
                                .find(|(k, _)| k == "path" || k == "file")
                                .and_then(|(_, v)| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if !path.is_empty() {
                                let size = f
                                    .iter()
                                    .find(|(k, _)| k == "size")
                                    .and_then(|(_, v)| v.as_f64())
                                    .map(|n| n as u16);
                                out.push(FontRef {
                                    role: role.clone(),
                                    path,
                                    size,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Value::String(path) => out.push(FontRef {
            role: "default".to_string(),
            path: path.clone(),
            size: None,
        }),
        Value::Array(arr) => {
            for item in arr {
                if let Value::Object(f) = item {
                    let role = f
                        .iter()
                        .find(|(k, _)| k == "role" || k == "name")
                        .and_then(|(_, v)| v.as_str())
                        .unwrap_or("default")
                        .to_string();
                    let path = f
                        .iter()
                        .find(|(k, _)| k == "path" || k == "file")
                        .and_then(|(_, v)| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let size = f
                        .iter()
                        .find(|(k, _)| k == "size")
                        .and_then(|(_, v)| v.as_f64())
                        .map(|n| n as u16);
                    if !path.is_empty() {
                        out.push(FontRef { role, path, size });
                    }
                }
            }
        }
        _ => {}
    }
}

fn collect_aliases(entries: &[(String, Value)], out: &mut BTreeMap<String, String>) {
    let Some(v) = get(entries, "aliases").or_else(|| get(entries, "icon_aliases")) else {
        return;
    };
    if let Value::Object(obj) = v {
        for (k, vv) in obj {
            if let Some(target) = vv.as_str() {
                out.insert(k.clone(), target.to_string());
            } else if let Some(target) = vv
                .get("alias")
                .and_then(|x| x.as_str())
                .or_else(|| vv.get("target").and_then(|x| x.as_str()))
            {
                out.insert(k.clone(), target.to_string());
            }
        }
    }
}

fn parse_overrides(
    entries: &[(String, Value)],
    colors: &BTreeMap<String, Color>,
) -> ThemeOverrides {
    let mut o = ThemeOverrides::default();
    let map = get(entries, "overrides").and_then(|v| v.as_object());
    let source = map.unwrap_or(entries);
    let read = |name: &str| -> Option<Color> {
        get(source, name)
            .and_then(parse_color)
            .or_else(|| colors.get(name).copied())
    };
    o.background = read("background");
    o.surface = read("surface").or_else(|| read("panel"));
    o.elevated = read("elevated");
    o.border = read("border");
    o.text = read("text");
    o.muted = read("muted");
    o.accent = read("accent");
    o.on_accent = read("on_accent");
    o.danger = read("danger").or_else(|| read("error"));
    o.success = read("success");
    o.hover = read("hover");
    o.selection = read("selection");
    o
}

fn parse_color(v: &Value) -> Option<Color> {
    match v {
        Value::Vector(values) => match values.as_slice() {
            [r, g, b] => Some(Color::rgba(*r, *g, *b, 1.0)),
            [r, g, b, a] => Some(Color::rgba(*r, *g, *b, *a)),
            _ => None,
        },
        Value::String(s) => parse_color_string(s),
        Value::Array(arr) => parse_color_array(arr),
        Value::Object(obj) => {
            let r = obj
                .iter()
                .find(|(k, _)| matches!(k.as_str(), "r" | "x"))
                .and_then(|(_, v)| v.as_f64());
            let g = obj
                .iter()
                .find(|(k, _)| matches!(k.as_str(), "g" | "y"))
                .and_then(|(_, v)| v.as_f64());
            let b = obj
                .iter()
                .find(|(k, _)| matches!(k.as_str(), "b" | "z"))
                .and_then(|(_, v)| v.as_f64());
            let a = obj
                .iter()
                .find(|(k, _)| matches!(k.as_str(), "a" | "w"))
                .and_then(|(_, v)| v.as_f64())
                .unwrap_or(1.0);
            if let (Some(r), Some(g), Some(b)) = (r, g, b) {
                return Some(if r > 1.0 || g > 1.0 || b > 1.0 || a > 1.0 {
                    Color::rgba8(
                        r.clamp(0.0, 255.0) as u8,
                        g.clamp(0.0, 255.0) as u8,
                        b.clamp(0.0, 255.0) as u8,
                        (if a <= 1.0 { a * 255.0 } else { a }).clamp(0.0, 255.0) as u8,
                    )
                } else {
                    Color::rgba(r as f32, g as f32, b as f32, a as f32)
                });
            }
            if let Some(inner) = obj
                .iter()
                .find(|(k, _)| k == "color" || k == "value")
                .map(|(_, v)| v)
            {
                return parse_color(inner);
            }
            None
        }
        _ => None,
    }
}
fn parse_color_array(arr: &[Value]) -> Option<Color> {
    let nums: Vec<f64> = arr.iter().filter_map(|v| v.as_f64()).collect();
    match nums.len() {
        3 => Some(color_from_scale(nums[0], nums[1], nums[2], 1.0)),
        4 => Some(color_from_scale(nums[0], nums[1], nums[2], nums[3])),
        _ => None,
    }
}
fn color_from_scale(r: f64, g: f64, b: f64, a: f64) -> Color {
    if r > 1.0 || g > 1.0 || b > 1.0 || a > 1.0 {
        Color::rgba8(
            r.clamp(0.0, 255.0) as u8,
            g.clamp(0.0, 255.0) as u8,
            b.clamp(0.0, 255.0) as u8,
            a.clamp(0.0, 255.0) as u8,
        )
    } else {
        Color::rgba(r as f32, g as f32, b as f32, a as f32)
    }
}
fn parse_color_string(s: &str) -> Option<Color> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    match s.to_ascii_lowercase().as_str() {
        "white" => Some(Color::WHITE),
        "black" => Some(Color::BLACK),
        "transparent" => Some(Color::TRANSPARENT),
        _ => None,
    }
}
fn parse_hex_color(hex: &str) -> Option<Color> {
    let hex = hex.trim();
    let bytes = hex.as_bytes();
    let val = |i: usize| -> Option<u8> {
        let c = *bytes.get(i)? as char;
        c.to_digit(16).map(|d| d as u8)
    };
    match bytes.len() {
        6 => Some(Color::rgba8(
            (val(0)? << 4) | val(1)?,
            (val(2)? << 4) | val(3)?,
            (val(4)? << 4) | val(5)?,
            255,
        )),
        8 => Some(Color::rgba8(
            (val(0)? << 4) | val(1)?,
            (val(2)? << 4) | val(3)?,
            (val(4)? << 4) | val(5)?,
            (val(6)? << 4) | val(7)?,
        )),
        3 => Some(Color::rgba8(
            (val(0)? << 4) | val(0)?,
            (val(1)? << 4) | val(1)?,
            (val(2)? << 4) | val(2)?,
            255,
        )),
        4 => Some(Color::rgba8(
            (val(0)? << 4) | val(0)?,
            (val(1)? << 4) | val(1)?,
            (val(2)? << 4) | val(2)?,
            (val(3)? << 4) | val(3)?,
        )),
        _ => None,
    }
}

/// The keys of a skin that are read by name and are not tokens of their own.
const RESERVED_KEYS: &[&str] = &[
    "name",
    "title",
    "theme",
    "mode",
    "base",
    "inherit",
    "extends",
    "sprites",
    "font",
    "fonts",
    "icons",
    "regions",
    "themes",
    "overrides",
    "aliases",
    "icon_aliases",
    "colors",
    "palette",
    "styles",
    "tokens",
    "metrics",
];

fn display_path(path: &str) -> &str {
    if path.is_empty() { "skin" } else { path }
}

/// Puts `item` in the list in place of the one with its name, or at the end.
fn upsert<T>(list: &mut Vec<T>, item: T, name: impl Fn(&T) -> String) {
    let wanted = name(&item);
    match list.iter_mut().find(|existing| name(existing) == wanted) {
        Some(existing) => *existing = item,
        None => list.push(item),
    }
}

/// `above` laid over `below`, key by key, the order of `below` kept and new keys following.
/// The folder of themes next to a skin file.
const THEME_FOLDER: &str = "themes";

/// The most skins a skin can inherit from in a row, as in C#.
const MAX_INHERITANCE: usize = 8;

/// What a theme cannot say: a theme is colours and art, the font, the size of text and the sheet are the skin's.
const SKIN_ONLY_KEYS: &[&str] = &[
    "font",
    "fonts",
    "text_scale",
    "text_sizes",
    "art_scale",
    "sheet",
    "sprites",
    "inherit",
    "themes",
    "theme",
    "icon_scale",
    "icon_blink",
    "icon_sets",
    "button_padding",
    "progress_inset",
    "toggle_size",
    "spacing",
    "smooth",
    "progress_fill_over_frame",
];

fn check_theme(name: &str, entries: &[(String, Value)], place: &str) -> Result<(), SkinLoadError> {
    for (key, value) in entries {
        if matches!(key.as_str(), "title" | "art" | "base") && value.as_str().is_none() {
            return Err(SkinLoadError::new(format!("{place}.{key} has to be text.")));
        }
        if key == "base" && matches!(value, Value::String(base) if base == name) {
            return Err(SkinLoadError::new(format!("{place} is based on itself.")));
        }
        if SKIN_ONLY_KEYS.contains(&key.as_str()) {
            return Err(SkinLoadError::new(format!(
                "{place}: '{key}' isn't something a theme has, a theme is colours and art, '{key}' belongs in the skin."
            )));
        }
    }
    Ok(())
}

fn merge_objects(below: Option<&Value>, above: &[(String, Value)]) -> Value {
    let mut merged: Vec<(String, Value)> = below
        .and_then(Value::as_object)
        .map(<[_]>::to_vec)
        .unwrap_or_default();
    for (key, value) in above {
        match merged.iter_mut().find(|(k, _)| k == key) {
            Some((_, existing)) => *existing = value.clone(),
            None => merged.push((key.clone(), value.clone())),
        }
    }
    Value::Object(merged)
}

/// A region is the name of a sprite, or `{ sprite: "bar_fill", tint: vec(..), text_color: vec(..) }`.
fn parse_region(value: &Value) -> Option<SkinRegion> {
    match value {
        Value::String(sprite) => Some(SkinRegion {
            sprite: sprite.clone(),
            tint: None,
            text_color: None,
        }),
        Value::Object(fields) => Some(SkinRegion {
            sprite: get_string(fields, "sprite")?,
            tint: get(fields, "tint").and_then(parse_color),
            text_color: get(fields, "text_color").and_then(parse_color),
        }),
        _ => None,
    }
}
