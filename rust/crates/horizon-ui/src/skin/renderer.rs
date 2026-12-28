use std::collections::BTreeMap;
use std::sync::Arc;

use horizon_atlas::{AsepriteFile, NineSlice, SpriteDefinition, SpriteSheetDefinition};
use horizon_core::{Insets, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Color, Filter, Image};
use horizon_hidl::Value;

use super::{AssetResolver, SkinLoadError, SkinPack, SkinRegion, SurfaceState, SurfaceStyles};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkinState {
    Normal,
    Hover,
    Pressed,
    Disabled,
    Focused,
    /// A button that is the one chosen of its row, a tab that is open.
    Selected,
}

impl SkinState {
    /// The state of a surface style that stands for this one: a focused component is the `default` one.
    pub fn surface_state(self) -> SurfaceState {
        match self {
            Self::Normal => SurfaceState::Normal,
            Self::Hover => SurfaceState::Hover,
            Self::Pressed => SurfaceState::Pressed,
            Self::Disabled => SurfaceState::Disabled,
            Self::Focused => SurfaceState::Default,
            Self::Selected => SurfaceState::Selected,
        }
    }

    /// The ending of the name of the sprite that is drawn in this state, first choice first.
    pub fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Normal => &[""],
            Self::Hover => &["_hover"],
            Self::Pressed => &["_pressed"],
            Self::Disabled => &["_disabled"],
            Self::Focused => &["_focused", "_focus", "_selected"],
            Self::Selected => &["_selected"],
        }
    }

    /// The ending that names the sprite of this state first.
    pub fn suffix(self) -> &'static str {
        self.suffixes()[0]
    }
}

/// A resolved 2D skin sprite/region ready for drawing.
#[derive(Debug, Clone)]
pub struct SkinSprite {
    pub image: Image,
    /// Source rectangle in image pixels (the first frame).
    pub source: Rect,
    /// Optional nine-slice border in source pixels.
    pub nine_slice: Option<NineSlice>,
    /// Content insets in logical pixels.
    pub content_insets: Insets,
    /// Source pixels per logical pixel (the reciprocal of how many pixels every pixel of art is drawn as).
    pub scale: f32,
    /// If true, borders/center are tiled instead of stretched when drawing nine-slice.
    pub tile: bool,
    /// Where every frame of an animated sprite is in the image, the first frame being `source`.
    pub frames: Vec<Rect>,
    /// How long every frame is shown for, in seconds.
    pub frame_time: f32,
    /// What the sprite is written on in, when it is not the skin's own ink.
    pub text_color: Option<Color>,
}

impl SkinSprite {
    pub fn logical_size(&self) -> glam::Vec2 {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        glam::Vec2::new(self.source.width / s, self.source.height / s)
    }

    /// The frame to draw `time` seconds into the animation, the first for a sprite that has one.
    pub fn frame_at(&self, time: f32) -> Rect {
        if self.frames.len() < 2 || !(self.frame_time > 0.0) || !time.is_finite() || time < 0.0 {
            return self.source;
        }
        let index = (time / self.frame_time) as usize % self.frames.len();
        self.frames[index]
    }

    /// The frame an icon is on `time` seconds in: played through once every `blink` seconds (at least as long as the
    /// play is) and left on the first frame in between, as C# does, a button that pressed itself over and over
    /// looked like it was flickering.
    pub fn icon_frame_at(&self, time: f32, blink: f32) -> Rect {
        let count = self.frames.len();
        if count < 2 || !(self.frame_time > 0.0) || !time.is_finite() || time <= 0.0 {
            return self.source;
        }
        let play = count as f32 * self.frame_time;
        let phase = time % play.max(blink);
        if phase < play {
            self.frames[(phase / self.frame_time) as usize % count]
        } else {
            self.source
        }
    }
}

/// What a name asked of the skin came to: the sprite, its tint and the ink to write on it with.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedRegion<'a> {
    pub sprite: &'a SkinSprite,
    pub tint: Color,
    pub text_color: Option<Color>,
}

/// How many aliases of aliases a name is followed through before it is taken for a cycle.
const MAX_ALIAS_HOPS: usize = 8;

/// Resolves and draws themed UI sprites from a [`SkinPack`] + asset bytes.
#[derive(Debug, Clone)]
pub struct SkinRenderer {
    sprites: BTreeMap<String, SkinSprite>,
    regions: BTreeMap<String, SkinRegion>,
    pub dpi_scale: f32,
    /// What everything is multiplied with when it is disabled.
    pub disabled_tint: Color,
    /// The ink of the skin, for what the sprite it is written on does not say.
    pub text_color: Option<Color>,
    /// The ramps and edges the skin gives to the surfaces of its components, drawn before any sprite of the same name.
    pub surface_styles: SurfaceStyles,
}

impl Default for SkinRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SkinRenderer {
    pub fn new() -> Self {
        Self {
            sprites: BTreeMap::new(),
            regions: BTreeMap::new(),
            dpi_scale: 1.0,
            disabled_tint: Color::rgba(1.0, 1.0, 1.0, 0.45),
            text_color: None,
            surface_styles: SurfaceStyles::default(),
        }
    }

    pub fn with_dpi_scale(mut self, dpi_scale: f32) -> Self {
        self.dpi_scale = if dpi_scale > 0.0 { dpi_scale } else { 1.0 };
        self
    }

    pub fn insert(&mut self, name: impl Into<String>, sprite: SkinSprite) {
        self.sprites.insert(name.into(), sprite);
    }

    pub fn get(&self, name: &str) -> Option<&SkinSprite> {
        self.sprites.get(name)
    }

    /// How many sprites it can draw.
    pub fn len(&self) -> usize {
        self.sprites.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sprites.is_empty()
    }

    /// Whether a name is asked for by a sprite or a region of the skin.
    pub fn has(&self, name: &str) -> bool {
        self.sprites.contains_key(name) || self.regions.contains_key(name)
    }

    /// What a component that asks for `name` in `state` gets. The sprite named for the state (`button_hover`) comes
    /// first, then the one of the region the name is of, then the plain one. A name nobody has is `None`.
    pub fn region(&self, name: &str, state: SkinState) -> Option<ResolvedRegion<'_>> {
        for suffix in state.suffixes() {
            let key = format!("{name}{suffix}");
            if let Some(found) = self.find(&key) {
                return Some(found);
            }
            if let Some(region) = self.regions.get(name) {
                let key = format!("{}{suffix}", region.sprite);
                if let Some(sprite) = self.sprites.get(&key) {
                    return Some(ResolvedRegion {
                        sprite,
                        tint: region.tint.unwrap_or(Color::WHITE),
                        text_color: region.text_color.or(sprite.text_color),
                    });
                }
            }
        }
        if state != SkinState::Normal {
            let normal = format!("{name}_normal");
            if let Some(found) = self.find(&normal) {
                return Some(found);
            }
        }
        self.find(name)
    }

    /// A key that is a region (what it says) or a sprite (as it is).
    fn find(&self, key: &str) -> Option<ResolvedRegion<'_>> {
        if let Some(region) = self.regions.get(key) {
            if let Some(sprite) = self.sprites.get(&region.sprite) {
                return Some(ResolvedRegion {
                    sprite,
                    tint: region.tint.unwrap_or(Color::WHITE),
                    text_color: region.text_color.or(sprite.text_color),
                });
            }
        }
        self.sprites.get(key).map(|sprite| ResolvedRegion {
            sprite,
            tint: Color::WHITE,
            text_color: sprite.text_color,
        })
    }

    /// Resolve sprite by control name and state with fallbacks.
    pub fn resolve(&self, name: &str, state: SkinState) -> Option<&SkinSprite> {
        self.region(name, state).map(|found| found.sprite)
    }

    /// Resolve using SkinPack aliases/icon/sprite refs by name.
    pub fn resolve_pack_name<'a>(
        &'a self,
        pack: &'a SkinPack,
        name: &str,
        state: SkinState,
    ) -> Option<&'a SkinSprite> {
        // A name is a sprite, or an alias of another name (`aliases`, or an icon whose "file" is the name of another
        // sprite: `up: "arrow_up"`), which may itself be an alias, as far as the skin chains them.
        let mut at = name;
        for _ in 0..=MAX_ALIAS_HOPS {
            if let Some(s) = self.resolve(at, state) {
                return Some(s);
            }
            let next = pack.aliases.get(at).map(String::as_str).or_else(|| {
                pack.icons
                    .iter()
                    .find(|icon| icon.name == at && icon.path != at)
                    .map(|icon| icon.path.as_str())
            });
            at = next?;
        }
        None
    }

    /// The ink to write on the sprite of `name` in `state` with: the sprite's own, or the skin's.
    pub fn text_color(&self, name: &str, state: SkinState) -> Option<Color> {
        self.region(name, state)
            .and_then(|found| found.text_color)
            .or(self.text_color)
    }

    /// Builds the renderer of a skin: every sprite its sprite sheet script names, cut out of the art it lives in,
    /// in the theme of the pack, and the regions it names. Plain image files the pack lists are read too.
    ///
    /// Sheets, includes, inherited definitions, layers and external tilesets all use
    /// the resolver's asset namespace. A filesystem root is optional.
    pub fn from_skin(
        pack: &SkinPack,
        resolver: &impl AssetResolver,
    ) -> Result<Self, SkinLoadError> {
        let mut out = Self::from_pack(pack, resolver);
        out.regions = pack.regions.clone();
        out.surface_styles = pack.metrics.surface_styles.clone();
        let colors = &pack.tokens.colors;
        out.text_color = colors
            .get("text_color")
            .or_else(|| colors.get("control_text_color"))
            .copied();
        if let Some(tint) = colors.get("disabled_tint") {
            out.disabled_tint = *tint;
        }
        let Some(sheet_path) = pack.sheet.as_deref() else {
            return Ok(out);
        };
        let art_scale = if pack.art_scale > 0.0 {
            pack.art_scale
        } else {
            1.0
        };
        let filter = if pack.metrics.smooth == Some(true) {
            Filter::Linear
        } else {
            Filter::Nearest
        };
        out.load_sheet(
            sheet_path,
            pack.theme_name.as_deref(),
            pack.art_theme(),
            art_scale,
            filter,
            resolver,
        )?;
        Ok(out)
    }

    fn load_sheet(
        &mut self,
        sheet_path: &str,
        theme_name: Option<&str>,
        art_theme: Option<&str>,
        art_scale: f32,
        filter: Filter,
        resolver: &impl AssetResolver,
    ) -> Result<(), SkinLoadError> {
        let fail = |message: String| SkinLoadError {
            message: format!("{sheet_path}: {message}"),
        };
        let sheet = SpriteSheetDefinition::open_with_bytes(sheet_path, |path| {
            read_art(path, resolver).ok_or_else(|| format!("missing sheet dependency {path}"))
        })
        .map_err(|error| fail(error.to_string()))?;

        if !sheet.themes.is_empty() {
            if let Some(art) = art_theme {
                if !sheet.themes.contains_key(art) {
                    let has: Vec<&str> = sheet.themes.keys().map(String::as_str).collect();
                    let label = theme_name.unwrap_or(art);
                    return Err(SkinLoadError {
                        message: format!(
                            "Theme '{label}' uses the sprite '{art}', which doesn't exist in the sprite sheet. Available: {}.",
                            has.join(", ")
                        ),
                    });
                }
            }
        }

        let mut art = ArtCache::new(filter);
        for name in sheet.sprites.keys() {
            let Some(definition) = sheet.resolve(name, art_theme) else {
                continue;
            };
            let Some(image) = art.image(&definition, resolver)? else {
                continue;
            };
            if let Some(sprite) = sprite_of(&definition, image, art_scale) {
                self.sprites.insert(name.clone(), sprite);
            }
        }
        Ok(())
    }

    /// Build a simple renderer from SkinPack sprite refs using caller-provided bytes.
    /// The resolver returns image bytes (PNG/encoded image supported by `Image::decode`).
    /// Sprite metadata (nine-slice/insets/scale/tile) is read from pack styles when present.
    pub fn from_pack(pack: &SkinPack, resolver: &impl AssetResolver) -> Self {
        let mut out = Self::new();
        for sprite in &pack.sprites {
            out.insert_file(pack, &sprite.name, &sprite.path, resolver);
        }
        // icons can also be drawable sprites
        for icon in &pack.icons {
            if out.sprites.contains_key(&icon.name) {
                continue;
            }
            out.insert_file(pack, &icon.name, &icon.path, resolver);
        }
        out
    }

    fn insert_file(
        &mut self,
        pack: &SkinPack,
        name: &str,
        path: &str,
        resolver: &impl AssetResolver,
    ) {
        let Some(bytes) = resolver.read(path) else {
            return;
        };
        let Ok(image) = Image::decode(&bytes, Filter::Linear) else {
            return;
        };
        let size = image.size();
        let meta = sprite_meta(pack, name);
        self.insert(
            name.to_owned(),
            SkinSprite {
                image,
                source: Rect::new(0.0, 0.0, size.x, size.y),
                nine_slice: meta.nine_slice,
                content_insets: meta.insets,
                scale: meta.scale,
                tile: meta.tile,
                frames: Vec::new(),
                frame_time: 0.0,
                text_color: None,
            },
        );
    }

    pub fn content_insets(&self, name: &str, state: SkinState) -> Insets {
        self.resolve(name, state)
            .map(|s| s.content_insets)
            .unwrap_or_default()
    }

    /// Draw a themed sprite into `dest` (logical rect). Falls back to no-op if missing.
    pub fn draw(
        &self,
        canvas: &mut impl Draw2D,
        name: &str,
        state: SkinState,
        dest: Rect,
        tint: Color,
    ) -> bool {
        self.draw_at(canvas, name, state, dest, tint, 0.0)
    }

    /// Like [`draw`](Self::draw), with the frame an animated sprite is at `time` seconds in, and the tint of the
    /// region multiplied into `tint`. A disabled state is drawn in the skin's disabled tint when it has no sprite of its own.
    pub fn draw_at(
        &self,
        canvas: &mut impl Draw2D,
        name: &str,
        state: SkinState,
        dest: Rect,
        tint: Color,
        time: f32,
    ) -> bool {
        if self.surface(canvas, name, state, dest, tint, None) {
            return true;
        }
        let Some(found) = self.region(name, state) else {
            return false;
        };
        let mut tint = multiply(tint, found.tint);
        if state == SkinState::Disabled
            && !self.has(&format!("{name}{}", SkinState::Disabled.suffix()))
        {
            tint = multiply(tint, self.disabled_tint);
        }
        draw_sprite(canvas, found.sprite, dest, tint, time, self.dpi_scale);
        true
    }

    /// The sprite an icon is drawn with, named as the text says it (`[icon:pad_a]`, in the set of icons `set` when it
    /// is not empty): the name the set gives it, the icon the skin declares or a sprite of that name.
    pub fn icon<'a>(&'a self, pack: &'a SkinPack, name: &str, set: &str) -> Option<&'a SkinSprite> {
        self.resolve_pack_name(pack, pack.resolve_icon(name, set), SkinState::Normal)
    }

    /// Draws an icon into `dest` at a moment in time (see [`SkinSprite::icon_frame_at`]). False when the skin has none.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_icon(
        &self,
        canvas: &mut impl Draw2D,
        pack: &SkinPack,
        name: &str,
        set: &str,
        dest: Rect,
        tint: Color,
        time: f32,
    ) -> bool {
        let Some(sprite) = self.icon(pack, name, set) else {
            return false;
        };
        if dest.is_empty() {
            return true;
        }
        canvas.sprite(
            &sprite.image,
            sprite.icon_frame_at(time, pack.icon_blink()),
            dest,
            tint,
        );
        true
    }

    /// How big an icon is in a line of text `line` tall: as tall as the line made bigger by the skin's `icon_scale`
    /// (or as tall as the skin says that icon is), as wide as the art is for its height.
    pub fn icon_size(
        &self,
        pack: &SkinPack,
        name: &str,
        set: &str,
        line: f32,
    ) -> Option<glam::Vec2> {
        let resolved = pack.resolve_icon(name, set);
        let sprite = self.icon(pack, name, set)?;
        let art = sprite.logical_size();
        if art.y <= 0.0 {
            return None;
        }
        let height = match pack.icon_heights.get(resolved) {
            Some(height) if *height > 0.0 => *height * (line / art.y.max(1.0)).max(0.0),
            _ => (line * pack.icon_scale()).max(1.0),
        };
        Some(glam::Vec2::new(height * art.x / art.y, height))
    }

    /// Paints the style the skin gives to the surface `role` in `state` (`surface_styles`) into `dest`, `radius` over
    /// the style's own when given. False when the skin has none, and then nothing is drawn.
    pub fn surface(
        &self,
        canvas: &mut impl Draw2D,
        role: &str,
        state: SkinState,
        dest: Rect,
        tint: Color,
        radius: Option<f32>,
    ) -> bool {
        self.surface_styles
            .draw(canvas, role, state.surface_state(), dest, tint, radius)
    }

    /// [`surface`](Self::surface) for a state a [`SkinState`] cannot say (`selected_unfocused`, `inactive`), running
    /// the ramp left to right when `across`.
    #[allow(clippy::too_many_arguments)]
    pub fn surface_in(
        &self,
        canvas: &mut impl Draw2D,
        role: &str,
        state: SurfaceState,
        dest: Rect,
        tint: Color,
        radius: Option<f32>,
        across: bool,
    ) -> bool {
        self.surface_styles
            .draw_across(canvas, role, state, dest, tint, radius, across)
    }

    /// Whether the skin has a style for the surface `role` (C# `UISkin.HasSurface`).
    pub fn has_surface(&self, role: &str) -> bool {
        self.surface_styles.has(role, SurfaceState::Normal)
    }

    /// Draw using pack alias/name resolution.
    pub fn draw_pack(
        &self,
        canvas: &mut impl Draw2D,
        pack: &SkinPack,
        name: &str,
        state: SkinState,
        dest: Rect,
        tint: Color,
    ) -> bool {
        if pack
            .metrics
            .surface_styles
            .draw(canvas, name, state.surface_state(), dest, tint, None)
        {
            return true;
        }
        let Some(sprite) = self.resolve_pack_name(pack, name, state) else {
            return false;
        };
        draw_sprite(canvas, sprite, dest, tint, 0.0, self.dpi_scale);
        true
    }
}

/// The art the sprites of a sheet are cut out of, read once however many sprites are in it: a file is decoded
/// once, a theme layer of it is rendered once.
struct ArtCache {
    filter: Filter,
    files: BTreeMap<String, Option<Arc<AsepriteFile>>>,
    images: BTreeMap<(String, Option<String>), Image>,
}

impl ArtCache {
    fn new(filter: Filter) -> Self {
        Self {
            filter,
            files: BTreeMap::new(),
            images: BTreeMap::new(),
        }
    }

    /// The image a sprite is cut out of, `None` for art that is not there.
    fn image(
        &mut self,
        definition: &SpriteDefinition,
        resolver: &impl AssetResolver,
    ) -> Result<Option<Image>, SkinLoadError> {
        let key = (definition.image_path.clone(), definition.layer.clone());
        if let Some(image) = self.images.get(&key) {
            return Ok(Some(image.clone()));
        }
        let path = definition.image_path.as_str();
        let lower = path.to_ascii_lowercase();
        let image = if lower.ends_with(".aseprite") || lower.ends_with(".ase") {
            let Some(file) = self.file(path, resolver)? else {
                return Ok(None);
            };
            let linked = |path: &str| {
                read_art(path, resolver).ok_or_else(|| format!("missing tileset {path}"))
            };
            let rendered = match definition.layer.as_deref() {
                Some(layer) if file.has_layer(layer) => {
                    file.render_frame_layer_with_resolver(0, layer, linked)
                }
                _ => file.render_frame_with_resolver(0, linked),
            }
            .map_err(|error| SkinLoadError {
                message: format!("{path}: {error}"),
            })?;
            Image::from_rgba(
                rendered.width,
                rendered.height,
                rendered.pixels,
                self.filter,
            )
            .map_err(|error| SkinLoadError {
                message: format!("{path}: {error}"),
            })?
        } else {
            let Some(bytes) = read_art(path, resolver) else {
                return Ok(None);
            };
            Image::decode(&bytes, self.filter).map_err(|error| SkinLoadError {
                message: format!("{path}: {error}"),
            })?
        };
        self.images.insert(key, image.clone());
        Ok(Some(image))
    }

    fn file(
        &mut self,
        path: &str,
        resolver: &impl AssetResolver,
    ) -> Result<Option<Arc<AsepriteFile>>, SkinLoadError> {
        if let Some(file) = self.files.get(path) {
            return Ok(file.clone());
        }
        let parsed = match read_art(path, resolver) {
            Some(bytes) => Some(Arc::new(AsepriteFile::parse_at(bytes, path).map_err(
                |error| SkinLoadError {
                    message: format!("{path}: {error}"),
                },
            )?)),
            None => None,
        };
        self.files.insert(path.to_owned(), parsed.clone());
        Ok(parsed)
    }
}

fn read_art(path: &str, resolver: &impl AssetResolver) -> Option<Vec<u8>> {
    resolver.read(&super::normalize_path(path))
}

/// A sprite of the sheet cut out of its image.
fn sprite_of(definition: &SpriteDefinition, image: Image, art_scale: f32) -> Option<SkinSprite> {
    let size = image.size();
    let frame = |x: i32, y: i32| {
        Rect::new(
            x as f32,
            y as f32,
            definition.width as f32,
            definition.height as f32,
        )
    };
    let in_bounds = |rect: Rect| {
        rect.x >= 0.0
            && rect.y >= 0.0
            && rect.x + rect.width <= size.x + 0.5
            && rect.y + rect.height <= size.y + 0.5
    };
    if definition.width <= 0
        || definition.height <= 0
        || !in_bounds(frame(definition.x, definition.y))
    {
        return None;
    }
    let frame_count = definition.frame_count().max(1);
    let mut frames = Vec::with_capacity(frame_count as usize);
    for index in 0..frame_count {
        let (x, y) = definition.frame_at(index);
        let rect = frame(x, y);
        if !in_bounds(rect) {
            return None;
        }
        frames.push(rect);
    }
    let source = frames[0];
    let drawn_at = if definition.scale > 0.0 {
        definition.scale
    } else {
        art_scale
    };
    let [left, top, right, bottom] = definition.border;
    let nine_slice =
        (left > 0.0 || top > 0.0 || right > 0.0 || bottom > 0.0).then_some(NineSlice {
            left,
            top,
            right,
            bottom,
        });
    let [cl, ct, cr, cb] = definition.content;
    Some(SkinSprite {
        image,
        source,
        nine_slice,
        content_insets: Insets {
            left: cl * drawn_at,
            top: ct * drawn_at,
            right: cr * drawn_at,
            bottom: cb * drawn_at,
        },
        scale: 1.0 / drawn_at,
        tile: false,
        frames,
        frame_time: definition.frame_time_seconds,
        text_color: definition
            .text_color
            .map(|[r, g, b, a]| Color::rgba(r, g, b, a)),
    })
}

fn multiply(a: Color, b: Color) -> Color {
    Color::rgba(a.r * b.r, a.g * b.g, a.b * b.b, a.a * b.a)
}

#[derive(Debug, Clone, Copy)]
struct SpriteMeta {
    nine_slice: Option<NineSlice>,
    insets: Insets,
    scale: f32,
    tile: bool,
}

fn sprite_meta(pack: &SkinPack, name: &str) -> SpriteMeta {
    // Look up styles/tokens by sprite name or generic keys.
    let mut meta = SpriteMeta {
        nine_slice: None,
        insets: Insets::default(),
        scale: 1.0,
        tile: false,
    };
    let style = pack
        .tokens
        .styles
        .get(name)
        .or_else(|| pack.tokens.styles.get(&format!("sprites.{name}")));
    if let Some(Value::Object(obj)) = style {
        let left = get_f32(obj, "left")
            .or_else(|| get_f32(obj, "slice_left"))
            .unwrap_or(0.0);
        let right = get_f32(obj, "right")
            .or_else(|| get_f32(obj, "slice_right"))
            .unwrap_or(0.0);
        let top = get_f32(obj, "top")
            .or_else(|| get_f32(obj, "slice_top"))
            .unwrap_or(0.0);
        let bottom = get_f32(obj, "bottom")
            .or_else(|| get_f32(obj, "slice_bottom"))
            .unwrap_or(0.0);
        if left > 0.0 || right > 0.0 || top > 0.0 || bottom > 0.0 {
            meta.nine_slice = Some(NineSlice {
                left,
                right,
                top,
                bottom,
            });
            meta.insets = Insets {
                left,
                top,
                right,
                bottom,
            };
        }
        if let Some(v) = get_f32(obj, "content_left") {
            meta.insets.left = v;
        }
        if let Some(v) = get_f32(obj, "content_top") {
            meta.insets.top = v;
        }
        if let Some(v) = get_f32(obj, "content_right") {
            meta.insets.right = v;
        }
        if let Some(v) = get_f32(obj, "content_bottom") {
            meta.insets.bottom = v;
        }
        if let Some(v) = get_f32(obj, "scale").or_else(|| get_f32(obj, "dpi_scale")) {
            if v > 0.0 {
                meta.scale = v;
            }
        }
        if let Some(v) = get_bool(obj, "tile").or_else(|| get_bool(obj, "repeat")) {
            meta.tile = v;
        }
    }
    meta
}

fn get_f32(obj: &[(String, horizon_hidl::Value)], key: &str) -> Option<f32> {
    obj.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.as_f64())
        .map(|n| n as f32)
}
fn get_bool(obj: &[(String, horizon_hidl::Value)], key: &str) -> Option<bool> {
    obj.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.as_bool())
}

fn draw_sprite(
    canvas: &mut impl Draw2D,
    sprite: &SkinSprite,
    dest: Rect,
    tint: Color,
    time: f32,
    dpi_scale: f32,
) {
    if dest.is_empty() {
        return;
    }
    let _dpi = if dpi_scale > 0.0 { dpi_scale } else { 1.0 };
    let source = sprite.frame_at(time);
    if let Some(ns) = sprite.nine_slice {
        draw_nine_slice(canvas, sprite, source, ns, dest, tint, sprite.tile);
    } else {
        canvas.sprite(&sprite.image, source, dest, tint);
    }
}

fn draw_nine_slice(
    canvas: &mut impl Draw2D,
    sprite: &SkinSprite,
    source: Rect,
    ns: NineSlice,
    dest: Rect,
    tint: Color,
    tile: bool,
) {
    // Source is in image pixels. ns borders are in source pixels.
    let s = source;
    let sl = ns.left.clamp(0.0, s.width);
    let sr = ns.right.clamp(0.0, s.width - sl);
    let st = ns.top.clamp(0.0, s.height);
    let sb = ns.bottom.clamp(0.0, s.height - st);
    let scw = (s.width - sl - sr).max(0.0);
    let sch = (s.height - st - sb).max(0.0);

    // Destination border sizes keep source pixel size scaled by sprite.scale.
    let scale = if sprite.scale > 0.0 {
        sprite.scale
    } else {
        1.0
    };
    let dl = (sl / scale).min(dest.width / 2.0);
    let dr = (sr / scale).min(dest.width / 2.0);
    let dt = (st / scale).min(dest.height / 2.0);
    let db = (sb / scale).min(dest.height / 2.0);
    let dcw = (dest.width - dl - dr).max(0.0);
    let dch = (dest.height - dt - db).max(0.0);

    let src = |x: f32, y: f32, w: f32, h: f32| Rect::new(s.x + x, s.y + y, w, h);
    let dst = |x: f32, y: f32, w: f32, h: f32| Rect::new(dest.x + x, dest.y + y, w, h);

    // corners
    if sl > 0.0 && st > 0.0 {
        canvas.sprite(
            &sprite.image,
            src(0.0, 0.0, sl, st),
            dst(0.0, 0.0, dl, dt),
            tint,
        );
    }
    if sr > 0.0 && st > 0.0 {
        canvas.sprite(
            &sprite.image,
            src(s.width - sr, 0.0, sr, st),
            dst(dest.width - dr, 0.0, dr, dt),
            tint,
        );
    }
    if sl > 0.0 && sb > 0.0 {
        canvas.sprite(
            &sprite.image,
            src(0.0, s.height - sb, sl, sb),
            dst(0.0, dest.height - db, dl, db),
            tint,
        );
    }
    if sr > 0.0 && sb > 0.0 {
        canvas.sprite(
            &sprite.image,
            src(s.width - sr, s.height - sb, sr, sb),
            dst(dest.width - dr, dest.height - db, dr, db),
            tint,
        );
    }

    // edges + center
    draw_span(
        canvas,
        sprite,
        src(sl, 0.0, scw, st),
        dst(dl, 0.0, dcw, dt),
        tint,
        tile,
        false,
    ); // top
    draw_span(
        canvas,
        sprite,
        src(sl, s.height - sb, scw, sb),
        dst(dl, dest.height - db, dcw, db),
        tint,
        tile,
        false,
    ); // bottom
    draw_span(
        canvas,
        sprite,
        src(0.0, st, sl, sch),
        dst(0.0, dt, dl, dch),
        tint,
        tile,
        true,
    ); // left
    draw_span(
        canvas,
        sprite,
        src(s.width - sr, st, sr, sch),
        dst(dest.width - dr, dt, dr, dch),
        tint,
        tile,
        true,
    ); // right
    draw_span(
        canvas,
        sprite,
        src(sl, st, scw, sch),
        dst(dl, dt, dcw, dch),
        tint,
        tile,
        true,
    ); // center
}

fn draw_span(
    canvas: &mut impl Draw2D,
    sprite: &SkinSprite,
    src: Rect,
    dst: Rect,
    tint: Color,
    tile: bool,
    tile_y: bool,
) {
    if src.width <= 0.0 || src.height <= 0.0 || dst.width <= 0.0 || dst.height <= 0.0 {
        return;
    }
    if !tile {
        canvas.sprite(&sprite.image, src, dst, tint);
        return;
    }
    // Tiled/repeated drawing for borders/center when requested.
    let step_x = if tile_y {
        dst.width
    } else {
        (src.width
            / (if sprite.scale > 0.0 {
                sprite.scale
            } else {
                1.0
            }))
        .max(1.0)
    };
    let step_y = if tile_y {
        (src.height
            / (if sprite.scale > 0.0 {
                sprite.scale
            } else {
                1.0
            }))
        .max(1.0)
    } else {
        dst.height
    };
    let mut y = 0.0;
    while y < dst.height - 0.01 {
        let h = (dst.height - y).min(step_y);
        let mut x = 0.0;
        while x < dst.width - 0.01 {
            let w = (dst.width - x).min(step_x);
            let sx = src.x;
            let sy = src.y;
            let sw = src.width * (w / step_x.max(0.001));
            let sh = src.height * (h / step_y.max(0.001));
            canvas.sprite(
                &sprite.image,
                Rect::new(sx, sy, sw.min(src.width), sh.min(src.height)),
                Rect::new(dst.x + x, dst.y + y, w, h),
                tint,
            );
            x += step_x;
            if !tile_y {
                break;
            }
        }
        y += step_y;
        if tile_y { /* continue */
        } else {
            break;
        }
    }
}

/// A widget in a skin's clothes: the sprite of the skin that is asked for by `name`, in the state the widget is in,
/// is drawn over its bounds, and the widget paints what is its own (its text, its glyphs, the focus ring) over it,
/// in the ink the sprite says. What the widget would have filled and outlined itself is left out, the theme it
/// paints with has no surface, border or hover of its own.
///
/// A skin that has no sprite for `name` leaves the widget as it is, with the fallback fill and border when given.
pub struct SkinnedSurface<W> {
    pub name: String,
    /// The state to draw in whatever the widget is in, for a button that is the chosen one of its row.
    pub state: SkinState,
    pub inner: W,
    pub skin: Option<Arc<SkinRenderer>>,
    pub fallback_fill: Option<Color>,
    pub fallback_border: Option<Color>,
    /// Multiplied into the tint of the sprite.
    pub tint: Color,
    /// Seconds it has been shown for, which an animated sprite is at the frame of.
    clock: f32,
}

impl<W> SkinnedSurface<W> {
    pub fn new(name: impl Into<String>, inner: W) -> Self {
        Self {
            name: name.into(),
            state: SkinState::Normal,
            inner,
            skin: None,
            fallback_fill: None,
            fallback_border: None,
            tint: Color::WHITE,
            clock: 0.0,
        }
    }

    /// The skin it is drawn with.
    pub fn with_skin(mut self, skin: Arc<SkinRenderer>) -> Self {
        self.skin = Some(skin);
        self
    }

    /// The state it is drawn in when the widget is in no other, `Selected` for the chosen one.
    pub fn state(mut self, state: SkinState) -> Self {
        self.state = state;
        self
    }

    pub fn inner(&self) -> &W {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    pub fn into_inner(self) -> W {
        self.inner
    }

    /// What the widget is doing, as the state of a sprite: what it can't do, then what is being done to it.
    fn state_of(&self, ctx: &crate::Paint<'_>) -> SkinState {
        if !ctx.enabled {
            SkinState::Disabled
        } else if ctx.pressed {
            SkinState::Pressed
        } else if self.state == SkinState::Selected {
            SkinState::Selected
        } else if ctx.hovered {
            SkinState::Hover
        } else if ctx.focused {
            SkinState::Focused
        } else {
            self.state
        }
    }
}

impl<W: crate::Widget> SkinnedSurface<W> {
    fn paint_decorated(&self, ctx: &mut crate::Paint<'_>, fraction: Option<f32>) {
        let state = self.state_of(ctx);
        let found = self
            .skin
            .as_ref()
            .and_then(|skin| skin.region(&self.name, state).map(|found| (skin, found)));
        let Some((skin, found)) = found else {
            let fill = self.fallback_fill.unwrap_or(ctx.theme.surface);
            let border = self.fallback_border.unwrap_or(ctx.theme.border);
            ctx.canvas.rounded_rect(ctx.bounds, 0.0, fill);
            ctx.canvas.stroke_rect(ctx.bounds, 0.0, 1.0, border);
            match fraction {
                Some(t) => self.inner.paint_between(ctx, t),
                None => self.inner.paint(ctx),
            }
            return;
        };

        skin.draw_at(
            ctx.canvas, &self.name, state, ctx.bounds, self.tint, self.clock,
        );

        // The widget paints on the sprite, in the ink the sprite is written in and with no ground of its own.
        let mut theme = *ctx.theme;
        theme.surface = Color::TRANSPARENT;
        theme.elevated = Color::TRANSPARENT;
        theme.border = Color::TRANSPARENT;
        theme.hover = Color::TRANSPARENT;
        if let Some(ink) = found.text_color.or(skin.text_color) {
            theme.text = ink;
            theme.on_accent = ink;
            theme.muted = Color::rgba(ink.r, ink.g, ink.b, ink.a * 0.66);
        }
        let insets = if self.inner.owns_chrome_bounds() {
            Insets::default()
        } else {
            found.sprite.content_insets
        };
        let bounds = Rect::new(
            ctx.bounds.x + insets.left,
            ctx.bounds.y + insets.top,
            (ctx.bounds.width - insets.left - insets.right).max(0.0),
            (ctx.bounds.height - insets.top - insets.bottom).max(0.0),
        );
        let mut inner = crate::Paint {
            canvas: &mut *ctx.canvas,
            font: ctx.font,
            theme: &theme,
            bounds,
            viewport: ctx.viewport,
            scale: ctx.scale,
            focused: ctx.focused,
            hovered: ctx.hovered,
            pressed: ctx.pressed,
            enabled: ctx.enabled,
        };
        match fraction {
            Some(t) => self.inner.paint_between(&mut inner, t),
            None => self.inner.paint(&mut inner),
        }
    }
}

impl<W: crate::Widget> crate::Widget for SkinnedSurface<W> {
    fn access_node(&self, bounds: Rect) -> Option<crate::accessibility::AccessNode> {
        self.inner.access_node(bounds)
    }
    fn theme_changed(&mut self, theme: &crate::Theme) {
        self.inner.theme_changed(theme)
    }
    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.inner.scale_changed(ui_scale, display_scale)
    }
    fn child_fade(&self, content: Rect) -> Option<(f32, f32)> {
        self.inner.child_fade(content)
    }
    fn measure(&self, font: &horizon_graphics::Font, available: glam::Vec2) -> glam::Vec2 {
        let size = self.inner.measure(font, available);
        let Some(skin) = &self.skin else {
            return size;
        };
        // The room the sprite wants round what is on it, and at least as big as the art.
        match skin.region(&self.name, SkinState::Normal) {
            Some(found) => {
                let insets = found.sprite.content_insets;
                let art = found.sprite.logical_size();
                glam::Vec2::new(
                    (size.x + insets.left + insets.right).max(
                        if found.sprite.nine_slice.is_some() {
                            0.0
                        } else {
                            art.x
                        },
                    ),
                    (size.y + insets.top + insets.bottom).max(
                        if found.sprite.nine_slice.is_some() {
                            0.0
                        } else {
                            art.y
                        },
                    ),
                )
            }
            None => size,
        }
    }

    fn paint(&self, ctx: &mut crate::Paint<'_>) {
        self.paint_decorated(ctx, None);
    }
    fn paint_between(&self, ctx: &mut crate::Paint<'_>, fraction: f32) {
        self.paint_decorated(ctx, Some(fraction));
    }
    fn interpolating(&self) -> bool {
        self.inner.interpolating()
    }
    fn window_panel(&self) -> Option<&crate::panels::WindowPanel> {
        self.inner.window_panel()
    }
    fn window_panel_mut(&mut self) -> Option<&mut crate::panels::WindowPanel> {
        self.inner.window_panel_mut()
    }
    fn event(&mut self, ctx: &mut crate::EventCtx, event: &horizon_input::Event) {
        self.inner.event(ctx, event)
    }
    fn shortcut(&mut self, ctx: &mut crate::EventCtx, event: &horizon_input::Event) {
        self.inner.shortcut(ctx, event)
    }
    fn cursor(&self, bounds: Rect, point: glam::Vec2) -> Option<crate::Cursor> {
        self.inner.cursor(bounds, point)
    }
    fn accepts_text(&self) -> bool {
        self.inner.accepts_text()
    }
    fn accepts_scroll(&self) -> bool {
        self.inner.accepts_scroll()
    }
    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        self.inner.accepts_scroll_in(bounds)
    }
    fn can_autoscroll_at(&self, bounds: Rect, point: glam::Vec2) -> (bool, bool) {
        self.inner.can_autoscroll_at(bounds, point)
    }
    fn autoscroll_at(&mut self, bounds: Rect, anchor: glam::Vec2, delta_px: glam::Vec2) -> bool {
        self.inner.autoscroll_at(bounds, anchor, delta_px)
    }
    fn scroll_area_hovered(&mut self, is_over: bool) -> bool {
        self.inner.scroll_area_hovered(is_over)
    }
    fn tooltip(&self) -> Option<&str> {
        self.inner.tooltip()
    }
    fn shields_pointer(&self, modal: bool) -> bool {
        self.inner.shields_pointer(modal)
    }
    fn subtree_interactive(&self) -> bool {
        self.inner.subtree_interactive()
    }
    fn contains_hit_point(
        &self,
        bounds: Rect,
        font: &horizon_graphics::Font,
        point: glam::Vec2,
    ) -> bool {
        self.inner.contains_hit_point(bounds, font, point)
    }
    fn hit_test_visible(&self) -> bool {
        self.inner.hit_test_visible()
    }
    fn child_shown(&self, index: usize) -> bool {
        self.inner.child_shown(index)
    }
    fn glass(&self) -> Option<horizon_graphics::effects::GlassParams> {
        self.inner.glass()
    }
    fn focusable(&self) -> bool {
        self.inner.focusable()
    }
    fn wants_tab(&self) -> bool {
        self.inner.wants_tab()
    }
    fn tick(&mut self, ctx: &mut crate::EventCtx, dt: f32) {
        // Art that moves holds still on its first frame for someone who asked the system for less motion.
        let moves = !crate::Appearance::current().reduce_motion;
        // Kept small, a frame of an animation is told by the rest of a long time all the same.
        if moves {
            self.clock = (self.clock + dt.max(0.0)) % 3600.0;
        } else {
            self.clock = 0.0;
        }
        let frame_time = self
            .skin
            .as_ref()
            .filter(|_| moves)
            .and_then(|skin| skin.region(&self.name, self.state))
            .filter(|found| found.sprite.frames.len() > 1 && found.sprite.frame_time > 0.0)
            .map(|found| found.sprite.frame_time);
        if let Some(wait) = frame_time {
            ctx.redraw_after(wait);
        }
        self.inner.tick(ctx, dt)
    }
    fn popup_overlay(&self) -> bool {
        self.inner.popup_overlay()
    }
    fn opens_with_arrows(&self) -> bool {
        self.inner.opens_with_arrows()
    }
    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.inner.overlay_hit_bounds(bounds, viewport)
    }
    fn reveal_descendant(&mut self, bounds: Rect, target: Rect) -> bool {
        self.inner.reveal_descendant(bounds, target)
    }
    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.inner.overlay_bounds(bounds, viewport)
    }
    fn paint_overlay(&self, ctx: &mut crate::Paint<'_>) {
        self.inner.paint_overlay(ctx)
    }
    fn clips_children(&self) -> bool {
        self.inner.clips_children()
    }
    fn shows_children(&self) -> bool {
        self.inner.shows_children()
    }
    fn center_accessory(&self) -> Option<crate::WidgetId> {
        self.inner.center_accessory()
    }
    fn set_accessory_bounds(&mut self, area: Option<Rect>, width: f32) {
        self.inner.set_accessory_bounds(area, width);
    }
    fn prepare_measure(&mut self, font: &horizon_graphics::Font) -> bool {
        self.inner.prepare_measure(font)
    }

    fn child_offset(&self) -> glam::Vec2 {
        self.inner.child_offset()
    }
    fn uses_host_surface(&self) -> bool {
        self.inner.uses_host_surface()
    }
    fn set_host_surface(&mut self, host: Option<crate::SurfaceContext>) -> bool {
        self.inner.set_host_surface(host)
    }
    fn provided_surface(&self, theme: &crate::Theme) -> Option<crate::SurfaceContext> {
        self.inner.provided_surface(theme)
    }
    fn child_insets(&self) -> Insets {
        self.inner.child_insets()
    }
    fn set_content_size(&mut self, size: glam::Vec2) {
        self.inner.set_content_size(size)
    }
}
