use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use horizon_hidl::Value;

use crate::{AsepriteFile, Error};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationDefinition {
    pub name: String,
    pub frames: u32,
    pub frame_time_seconds: f32,
    /// Step in pixels between frames (defaults to sprite width, 0).
    pub step: (i32, i32),
    /// Optional per-frame durations in seconds; empty or shorter falls back to `frame_time_seconds`.
    pub frame_durations: Vec<f32>,
    /// Optional explicit frame indices; empty means sequential `0..frames`.
    pub frame_indices: Vec<usize>,
    /// Playback direction.
    pub direction: crate::AnimationDirection,
    /// Repeat count (`0` = loop infinitely).
    pub repeat: u16,
}

impl AnimationDefinition {
    pub fn frame_duration_seconds(&self, index: usize) -> f32 {
        let len = self.frames.max(1) as usize;
        let idx = index % len;
        self.frame_durations
            .get(idx)
            .copied()
            .filter(|d| *d > 0.0)
            .unwrap_or_else(|| {
                if self.frame_time_seconds > 0.0 {
                    self.frame_time_seconds
                } else {
                    0.1
                }
            })
    }

    pub fn frame_index_at(&self, index: usize) -> usize {
        if self.frame_indices.is_empty() {
            index % (self.frames.max(1) as usize)
        } else {
            self.frame_indices[index % self.frame_indices.len()]
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpriteDefinition {
    pub name: String,
    pub image_path: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub border: [f32; 4],
    pub content: [f32; 4],
    pub frames: u32,
    pub frame_time_seconds: f32,
    pub step: (i32, i32),
    pub frame_positions: Option<Vec<(i32, i32)>>,
    pub frame_durations: Vec<f32>,
    pub frame_indices: Vec<usize>,
    pub direction: crate::AnimationDirection,
    pub repeat: u16,
    pub layer: Option<String>,
    pub scale: f32,
    pub text_color: Option<[f32; 4]>,
}

impl SpriteDefinition {
    pub fn is_nine_slice(&self) -> bool {
        self.border != [0.0; 4]
    }

    pub fn is_animated(&self) -> bool {
        self.frame_count() > 1
    }

    pub fn frame_count(&self) -> u32 {
        let base = if let Some(positions) = &self.frame_positions {
            (positions.len() as u32 + 1).max(1)
        } else {
            self.frames.max(1)
        };
        if self.frame_indices.is_empty() {
            base
        } else {
            base.max(self.frame_indices.len() as u32)
        }
    }

    pub fn frame_duration_seconds(&self, index: usize) -> f32 {
        let len = self.frame_count().max(1) as usize;
        let idx = index % len;
        self.frame_durations
            .get(idx)
            .copied()
            .filter(|d| *d > 0.0)
            .unwrap_or_else(|| {
                if self.frame_time_seconds > 0.0 {
                    self.frame_time_seconds
                } else {
                    0.1
                }
            })
    }

    pub fn frame_index_at(&self, frame: u32) -> usize {
        if self.frame_indices.is_empty() {
            frame as usize
        } else {
            self.frame_indices[(frame as usize) % self.frame_indices.len()]
        }
    }

    pub fn frame_at(&self, frame: u32) -> (i32, i32) {
        let mapped = self.frame_index_at(frame) as u32;
        if mapped == 0 {
            return (self.x, self.y);
        }
        if let Some(positions) = &self.frame_positions {
            let idx = (mapped - 1) as usize;
            if let Some(p) = positions.get(idx) {
                return *p;
            }
            return (self.x, self.y);
        }
        let (sx, sy) = if self.step == (0, 0) {
            (self.width, 0)
        } else {
            self.step
        };
        (self.x + mapped as i32 * sx, self.y + mapped as i32 * sy)
    }

    pub fn animation_definition(&self) -> AnimationDefinition {
        AnimationDefinition {
            name: self.name.clone(),
            frames: self.frame_count(),
            frame_time_seconds: if self.frame_time_seconds > 0.0 {
                self.frame_time_seconds
            } else {
                0.1
            },
            step: self.step,
            frame_durations: self.frame_durations.clone(),
            frame_indices: self.frame_indices.clone(),
            direction: self.direction,
            repeat: self.repeat,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ImageThemeMeta {
    block: (i32, i32),
    themes: HashMap<String, i32>,
    fallback: String,
    layered: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SpriteSheetDefinition {
    pub path: String,
    pub sprites: BTreeMap<String, SpriteDefinition>,
    pub animations: BTreeMap<String, AnimationDefinition>,
    pub themes: BTreeMap<String, ()>,
    sprite_image_meta: BTreeMap<String, ImageThemeMeta>,
}

impl SpriteSheetDefinition {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let path_str = path.to_string_lossy();
        if is_aseprite(path_str.as_ref()) {
            let doc = AsepriteFile::open(path)?;
            return Ok(Self::from_aseprite(path_str.as_ref(), &doc));
        }
        Self::load(path)
    }

    pub fn from_aseprite(path: impl Into<String>, doc: &AsepriteFile) -> Self {
        let path = crate::aseprite::normalize_virtual_path(&path.into());
        let mut def = Self {
            path: path.clone(),
            sprites: BTreeMap::new(),
            animations: BTreeMap::new(),
            themes: BTreeMap::new(),
            sprite_image_meta: BTreeMap::new(),
        };
        let w = doc.width() as i32;
        let h = doc.height() as i32;
        for tag in doc.tags() {
            let frames = tag.frame_count().max(1) as u32;
            let mut frame_durations = Vec::with_capacity(frames as usize);
            let mut frame_indices = Vec::with_capacity(frames as usize);
            let mut total_time = 0.0f32;
            for frame in tag.from_frame..=tag.to_frame {
                let d = doc
                    .frame_duration_seconds(frame as usize)
                    .filter(|v| *v > 0.0)
                    .unwrap_or(0.1);
                total_time += d;
                frame_durations.push(d);
                frame_indices.push((frame - tag.from_frame) as usize);
            }
            let frame_time = total_time / (frames as f32).max(1.0);
            let direction = crate::AnimationDirection::from(tag.direction);
            let reverse = matches!(tag.direction, crate::AsepriteTagDirection::Reverse);
            let start_frame = if reverse {
                tag.to_frame
            } else {
                tag.from_frame
            };
            if reverse {
                frame_durations.reverse();
            }
            let sprite = SpriteDefinition {
                name: tag.name.clone(),
                image_path: path.clone(),
                x: start_frame as i32 * w,
                y: 0,
                width: w,
                height: h,
                border: [0.0; 4],
                content: [0.0; 4],
                frames,
                frame_time_seconds: if frame_time > 0.0 { frame_time } else { 0.1 },
                step: (if reverse { -w } else { w }, 0),
                frame_positions: None,
                frame_durations,
                frame_indices,
                direction,
                repeat: tag.repeat,
                layer: None,
                scale: 0.0,
                text_color: None,
            };
            def.animations
                .insert(tag.name.clone(), sprite.animation_definition());
            def.sprites.insert(tag.name.clone(), sprite);
        }
        def
    }

    pub fn add_missing(&mut self, other: &Self) {
        // Match C# SpriteSheetDefinition.AddMissing: take sprites this sheet hasn't got.
        // Keep Rust-side animation/meta consistent for every sprite we actually add.
        for (name, sprite) in &other.sprites {
            if self.sprites.contains_key(name) {
                continue;
            }
            self.sprites.insert(name.clone(), sprite.clone());
            let anim = other
                .animations
                .get(name)
                .cloned()
                .unwrap_or_else(|| sprite.animation_definition());
            self.animations.entry(name.clone()).or_insert(anim);
            if let Some(meta) = other.sprite_image_meta.get(name) {
                self.sprite_image_meta.insert(name.clone(), meta.clone());
            }
        }
        for theme in other.themes.keys() {
            self.themes.insert(theme.clone(), ());
        }
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path)?;
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        Self::load_from_source(dir, path.to_string_lossy().as_ref(), &source)
    }

    pub fn load_from_source(
        base_dir: &Path,
        source_name: &str,
        source: &str,
    ) -> Result<Self, Error> {
        Self::load_from_source_with_resolver(base_dir, source_name, source, |inc| {
            let p = base_dir.join(inc);
            std::fs::read_to_string(&p).map_err(|e| format!("{inc}: {e}"))
        })
    }

    pub fn load_from_source_with_resolver<R>(
        base_dir: &Path,
        source_name: &str,
        source: &str,
        mut resolver: R,
    ) -> Result<Self, Error>
    where
        R: FnMut(&str) -> Result<String, String>,
    {
        let base_str = crate::aseprite::normalize_virtual_path(&base_dir.to_string_lossy());
        let root_name = normalize_source_virtual_path(&base_str, source_name);
        let mut visited = vec![root_name.clone()];
        let mut text_cb = |path: &str| resolver(path);
        let mut no_bytes: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>> = None;
        Self::load_from_source_internal(
            &base_str,
            &root_name,
            source,
            &mut text_cb,
            &mut no_bytes,
            &mut visited,
        )
    }

    /// Loads a `.hor` sheet purely from virtual paths and byte resolution (no `std::fs` calls),
    /// resolving includes, inherited sheets, and `themes: "layers"` `.aseprite` files on both
    /// native and `wasm32`.
    pub fn load_from_source_with_bytes<R>(
        source_path: &str,
        source: &str,
        resolve_bytes: R,
    ) -> Result<Self, Error>
    where
        R: FnMut(&str) -> Result<Vec<u8>, String>,
    {
        let root_name = crate::aseprite::normalize_virtual_path(source_path);
        let base_dir = crate::aseprite::parent_virtual_path(&root_name).to_string();
        let mut visited = vec![root_name.clone()];
        // Both callbacks drive the same resolver, so share it through a RefCell. The
        // callbacks are never re-entered while a resolver call is in flight.
        let resolve_bytes = std::cell::RefCell::new(resolve_bytes);
        let mut text_cb = |inc: &str| {
            let resolved = crate::aseprite::join_virtual_path(&base_dir, inc);
            let bytes = {
                let mut r = resolve_bytes.borrow_mut();
                (*r)(&resolved).or_else(|_| (*r)(inc))?
            };
            String::from_utf8(bytes).map_err(|e| format!("{resolved}: invalid UTF-8: {e}"))
        };
        let mut bytes_cb = |path: &str| {
            let norm = crate::aseprite::normalize_virtual_path(path);
            (*resolve_bytes.borrow_mut())(&norm)
        };
        let mut bytes_opt: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>> =
            Some(&mut bytes_cb);
        Self::load_from_source_internal(
            &base_dir,
            &root_name,
            source,
            &mut text_cb,
            &mut bytes_opt,
            &mut visited,
        )
    }

    /// Opens either an `.aseprite` file or a `.hor` sprite sheet using `resolve_bytes` without
    /// filesystem access.
    pub fn open_with_bytes<R>(source_path: &str, mut resolve_bytes: R) -> Result<Self, Error>
    where
        R: FnMut(&str) -> Result<Vec<u8>, String>,
    {
        let norm = crate::aseprite::normalize_virtual_path(source_path);
        let bytes = resolve_bytes(&norm).map_err(|e| Error::Io(format!("{norm}: {e}")))?;
        if is_aseprite(&norm) {
            let doc = AsepriteFile::parse_at(bytes, &norm)?;
            return Ok(Self::from_aseprite(norm, &doc));
        }
        let source = String::from_utf8(bytes)
            .map_err(|e| Error::Io(format!("{norm}: invalid UTF-8: {e}")))?;
        Self::load_from_source_with_bytes(&norm, &source, resolve_bytes)
    }

    fn load_from_source_internal(
        root_base: &str,
        source_name: &str,
        source: &str,
        text_resolver: &mut dyn FnMut(&str) -> Result<String, String>,
        byte_resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
        visited: &mut Vec<String>,
    ) -> Result<Self, Error> {
        let current_dir = crate::aseprite::parent_virtual_path(source_name);
        let globals = horizon_hidl::run_with_host_and_resolver(
            source,
            |_name, _args| Err("host calls aren't supported in a sprite definition".to_string()),
            |inc| {
                let target = if current_dir.is_empty() {
                    crate::aseprite::normalize_virtual_path(inc)
                } else {
                    crate::aseprite::join_virtual_path(current_dir, inc)
                };
                if let Some(rel) = relative_virtual_path(root_base, &target) {
                    if let Ok(text) = text_resolver(&rel) {
                        return Ok(text);
                    }
                }
                if let Ok(text) = text_resolver(&target) {
                    return Ok(text);
                }
                text_resolver(inc)
            },
        )
        .map_err(|e| Error::Io(e.to_string()))?;
        let sheet = globals
            .into_iter()
            .find(|(k, _)| k == "sheet")
            .map(|(_, v)| v)
            .ok_or_else(|| Error::Io(format!("{source_name}: top-level 'sheet' object missing")))?;
        let Value::Object(sheet_obj) = sheet else {
            return Err(Error::Io(format!(
                "{source_name}: 'sheet' must be an object"
            )));
        };
        let images = get_obj(&sheet_obj, "images")
            .ok_or_else(|| Error::Io(format!("{source_name}: sheet.images missing")))?;

        let mut def = Self {
            path: crate::aseprite::normalize_virtual_path(source_name),
            sprites: BTreeMap::new(),
            animations: BTreeMap::new(),
            themes: BTreeMap::new(),
            sprite_image_meta: BTreeMap::new(),
        };
        for (image_name, image_value) in images {
            let Value::Object(image_obj) = image_value else {
                return Err(Error::Io(format!(
                    "{source_name}: image '{image_name}' must be an object"
                )));
            };
            def.read_image(root_base, source_name, image_name, image_obj, byte_resolver)?;
        }

        if let Some(inherit) = get_value(&sheet_obj, "inherit") {
            def.read_inherit(
                root_base,
                source_name,
                inherit,
                text_resolver,
                byte_resolver,
                visited,
            )?;
        }

        Ok(def)
    }

    fn read_inherit(
        &mut self,
        root_base: &str,
        source_name: &str,
        inherit: &Value,
        text_resolver: &mut dyn FnMut(&str) -> Result<String, String>,
        byte_resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
        visited: &mut Vec<String>,
    ) -> Result<(), Error> {
        let (other, scale) = match inherit {
            Value::String(s) => (s.clone(), 0.0f32),
            Value::Object(obj) => {
                let Some(Value::String(s)) = get_value(obj, "sheet") else {
                    return Err(Error::Io(format!(
                        "{source_name}: inherit.sheet must be text"
                    )));
                };
                let scale = match get_value(obj, "scale") {
                    Some(v) => number(v).ok_or_else(|| {
                        Error::Io(format!("{source_name}: inherit.scale must be a number"))
                    })? as f32,
                    None => 0.0f32,
                };
                (s.clone(), scale)
            }
            _ => {
                return Err(Error::Io(format!(
                    "{source_name}: inherit must be text or an object"
                )));
            }
        };
        let current_dir = crate::aseprite::parent_virtual_path(source_name);
        let base_for_join = if current_dir.is_empty() {
            root_base
        } else {
            current_dir
        };
        let other_virtual = crate::aseprite::join_virtual_path(base_for_join, &other);
        if visited.iter().any(|p| p == &other_virtual) {
            return Err(Error::Io(format!(
                "{source_name}: circular inherit '{other_virtual}'"
            )));
        }
        visited.push(other_virtual.clone());

        let mut below = if let Some(br) = byte_resolver.as_deref_mut() {
            let bytes = br(&other_virtual)
                .or_else(|_| br(&other))
                .map_err(|e| Error::Io(format!("{other_virtual}: {e}")))?;
            if is_aseprite(&other_virtual) {
                let doc = AsepriteFile::parse_at(bytes, &other_virtual)?;
                Self::from_aseprite(&other_virtual, &doc)
            } else {
                let src = String::from_utf8(bytes)
                    .map_err(|e| Error::Io(format!("{other_virtual}: invalid UTF-8: {e}")))?;
                Self::load_from_source_internal(
                    root_base,
                    &other_virtual,
                    &src,
                    text_resolver,
                    byte_resolver,
                    visited,
                )?
            }
        } else if is_aseprite(&other_virtual) {
            Self::open(Path::new(&other_virtual))?
        } else {
            let rel = relative_virtual_path(root_base, &other_virtual);
            let resolved_src = rel
                .as_deref()
                .and_then(|r| text_resolver(r).ok())
                .or_else(|| text_resolver(&other_virtual).ok())
                .or_else(|| text_resolver(&other).ok());
            match resolved_src {
                Some(src) => Self::load_from_source_internal(
                    root_base,
                    &other_virtual,
                    &src,
                    text_resolver,
                    byte_resolver,
                    visited,
                )?,
                None => {
                    let fs_path = Path::new(base_for_join).join(&other);
                    let src = std::fs::read_to_string(&fs_path)?;
                    Self::load_from_source_internal(
                        root_base,
                        &other_virtual,
                        &src,
                        text_resolver,
                        byte_resolver,
                        visited,
                    )?
                }
            }
        };
        visited.pop();

        if scale > 0.0 {
            for sprite in below.sprites.values_mut() {
                if sprite.scale == 0.0 {
                    sprite.scale = scale;
                }
            }
        }
        for (name, sprite) in below.sprites {
            if !self.sprites.contains_key(&name) {
                self.sprites.insert(name.clone(), sprite.clone());
                if !self.animations.contains_key(&name) {
                    self.animations
                        .insert(name.clone(), sprite.animation_definition());
                }
                if let Some(meta) = below.sprite_image_meta.get(&name) {
                    self.sprite_image_meta.insert(name, meta.clone());
                }
            }
        }
        for (name, anim) in below.animations {
            self.animations.entry(name).or_insert(anim);
        }
        // Only the sprites come across: the themes of the sheet below are not this sheet's,
        // as in `SpriteSheetDefinition.Load` (use `add_missing` to take them as well).
        Ok(())
    }

    fn read_image(
        &mut self,
        root_base: &str,
        source_name: &str,
        image_name: &str,
        image: &[(String, Value)],
        byte_resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
    ) -> Result<(), Error> {
        let Some(Value::String(file)) = get_value(image, "file") else {
            return Err(Error::Io(format!(
                "{source_name}: image '{image_name}' has no file"
            )));
        };
        let current_dir = crate::aseprite::parent_virtual_path(source_name);
        let base_for_join = if current_dir.is_empty() {
            root_base
        } else {
            current_dir
        };
        let image_path = crate::aseprite::join_virtual_path(base_for_join, file);

        let mut block = (0i32, 0i32);
        if let Some(v) = get_value(image, "block") {
            block = match v {
                Value::Number(n) => (*n as i32, 0),
                Value::Vector(v) if v.len() >= 2 => (v[0] as i32, v[1] as i32),
                _ => {
                    return Err(Error::Io(format!(
                        "{source_name}: {image_name}.block invalid"
                    )));
                }
            };
        }

        let mut themes: HashMap<String, i32> = HashMap::new();
        let mut fallback = String::new();
        let mut layered = false;
        if let Some(v) = get_value(image, "themes") {
            match v {
                Value::String(s) if s == "layers" => {
                    if !is_aseprite(&image_path) {
                        return Err(Error::Io(format!(
                            "{source_name}: image '{image_name}' uses layer themes, but isn't an Aseprite file"
                        )));
                    }
                    let ase = if let Some(br) = byte_resolver.as_deref_mut() {
                        let bytes =
                            br(&image_path).map_err(|e| Error::Io(format!("{image_path}: {e}")))?;
                        AsepriteFile::parse_at(bytes, &image_path)?
                    } else {
                        AsepriteFile::open(&image_path)?
                    };
                    layered = true;
                    let layers: Vec<_> = ase.top_level_layers().collect();
                    if layers.is_empty() {
                        return Err(Error::Io(format!(
                            "{source_name}: image '{image_name}' uses layer themes, but '{image_path}' has no layers"
                        )));
                    }
                    for (idx, layer) in layers.into_iter().enumerate() {
                        if fallback.is_empty() {
                            fallback = layer.name.clone();
                        }
                        themes.insert(layer.name.clone(), idx as i32);
                        self.themes.insert(layer.name.clone(), ());
                    }
                }
                Value::Object(obj) => {
                    if block == (0, 0) {
                        return Err(Error::Io(format!(
                            "{source_name}: image '{image_name}' with themes requires block"
                        )));
                    }
                    for (name, idx) in obj {
                        let Some(n) = number(idx) else {
                            return Err(Error::Io(format!(
                                "{source_name}: {image_name}.themes.{name} must be a number"
                            )));
                        };
                        if fallback.is_empty() {
                            fallback = name.clone();
                        }
                        themes.insert(name.clone(), n as i32);
                        self.themes.insert(name.clone(), ());
                    }
                }
                _ => {
                    return Err(Error::Io(format!(
                        "{source_name}: {image_name}.themes invalid"
                    )));
                }
            }
        }

        if let Some(fb_value) = get_value(image, "fallback") {
            let Value::String(fb) = fb_value else {
                return Err(Error::Io(format!(
                    "{source_name}: {image_name}.fallback must be text"
                )));
            };
            if !themes.contains_key(fb) {
                return Err(Error::Io(format!(
                    "{source_name}: {image_name}.fallback unknown"
                )));
            }
            fallback = fb.clone();
        }

        let mut size = (0i32, 0i32);
        if let Some(v) = get_value(image, "size") {
            size = pair_i32(v)
                .ok_or_else(|| Error::Io(format!("{source_name}: {image_name}.size invalid")))?;
        }
        let mut cell = (0i32, 0i32);
        if let Some(v) = get_value(image, "cell") {
            cell = pair_i32(v)
                .ok_or_else(|| Error::Io(format!("{source_name}: {image_name}.cell invalid")))?;
            if size == (0, 0) {
                size = cell;
            }
        }
        let mut origin = (0i32, 0i32);
        if let Some(v) = get_value(image, "origin") {
            origin = pair_i32(v)
                .ok_or_else(|| Error::Io(format!("{source_name}: {image_name}.origin invalid")))?;
        }
        let scale = match get_value(image, "scale") {
            Some(v) => number(v).ok_or_else(|| {
                Error::Io(format!("{source_name}: {image_name}.scale must be a number"))
            })? as f32,
            None => 0.0f32,
        };

        let mut states: HashMap<String, i32> = HashMap::new();
        if let Some(v) = get_value(image, "states") {
            let Value::Object(obj) = v else {
                return Err(Error::Io(format!(
                    "{source_name}: {image_name}.states must be an object"
                )));
            };
            if block == (0, 0) {
                return Err(Error::Io(format!(
                    "{source_name}: image '{image_name}' with states requires block"
                )));
            }
            for (name, idx) in obj {
                let Some(n) = number(idx) else {
                    return Err(Error::Io(format!(
                        "{source_name}: {image_name}.states.{name} must be a number"
                    )));
                };
                states.insert(name.clone(), n as i32);
            }
        }

        let Some(sprites) = get_obj(image, "sprites") else {
            return Err(Error::Io(format!(
                "{source_name}: image '{image_name}' has no sprites"
            )));
        };

        let image_meta = ImageThemeMeta {
            block,
            themes,
            fallback,
            layered,
        };

        for (sprite_name, sprite_value) in sprites {
            let Value::Object(sprite_obj) = sprite_value else {
                return Err(Error::Io(format!(
                    "{source_name}: sprite '{sprite_name}' must be an object"
                )));
            };
            let (mut sprite, sprite_block) = read_sprite(
                source_name,
                sprite_name,
                sprite_obj,
                &image_path,
                size,
                cell,
                origin,
                scale,
            )?;
            if sprite_block != 0 && block != (0, 0) {
                shift_sprite(&mut sprite, block.0 * sprite_block, block.1 * sprite_block);
            }
            insert_sprite(&mut self.sprites, sprite_name.clone(), sprite.clone())?;
            self.animations
                .insert(sprite_name.clone(), sprite.animation_definition());
            if !image_meta.themes.is_empty() || image_meta.layered {
                self.sprite_image_meta
                    .insert(sprite_name.clone(), image_meta.clone());
            }
            for (state, offset) in &states {
                let mut st = sprite.clone();
                st.name = format!("{sprite_name}_{state}");
                shift_sprite(&mut st, block.0 * *offset, block.1 * *offset);
                let state_name = st.name.clone();
                self.animations
                    .insert(state_name.clone(), st.animation_definition());
                insert_sprite(&mut self.sprites, state_name.clone(), st)?;
                if !image_meta.themes.is_empty() || image_meta.layered {
                    self.sprite_image_meta
                        .insert(state_name, image_meta.clone());
                }
            }
        }
        Ok(())
    }

    pub fn resolve(&self, name: &str, theme: Option<&str>) -> Option<SpriteDefinition> {
        // Support name@theme#frame
        let mut base = name.to_string();
        let mut frame: Option<u32> = None;
        let mut theme_name = theme.map(|s| s.to_string());
        if let Some(hash) = base.rfind('#') {
            if let Ok(n) = base[(hash + 1)..].parse::<u32>() {
                frame = Some(n);
                base.truncate(hash);
            }
        }
        if let Some(at) = base.find('@') {
            theme_name = Some(base[(at + 1)..].to_string());
            base.truncate(at);
        }
        let mut sprite = self.sprites.get(&base)?.clone();
        if let Some(meta) = self.sprite_image_meta.get(&base) {
            if meta.layered {
                let selected = theme_name
                    .as_deref()
                    .filter(|t| meta.themes.is_empty() || meta.themes.contains_key(*t))
                    .map(str::to_string)
                    .unwrap_or_else(|| meta.fallback.clone());
                if !selected.is_empty() {
                    sprite.layer = Some(selected);
                }
            } else if meta.block != (0, 0) && !meta.themes.is_empty() {
                let theme_block = theme_name
                    .as_deref()
                    .and_then(|t| meta.themes.get(t).copied())
                    .or_else(|| meta.themes.get(&meta.fallback).copied())
                    .unwrap_or(0);
                if theme_block != 0 {
                    shift_sprite(
                        &mut sprite,
                        meta.block.0 * theme_block,
                        meta.block.1 * theme_block,
                    );
                }
            }
        } else if let Some(theme_name) = theme_name {
            if is_aseprite(&sprite.image_path) {
                sprite.layer = Some(theme_name);
            }
        }
        if let Some(frame) = frame {
            let total = sprite.frame_count().max(1);
            if frame >= total {
                return None;
            }
            let (x, y) = sprite.frame_at(frame);
            let frame_duration = sprite.frame_duration_seconds(frame as usize);
            sprite.x = x;
            sprite.y = y;
            sprite.frames = 1;
            sprite.frame_time_seconds = frame_duration;
            sprite.frame_positions = None;
            sprite.frame_durations.clear();
            sprite.frame_indices.clear();
            sprite.direction = crate::AnimationDirection::Forward;
            sprite.repeat = 0;
            sprite.name = format!("{}#{}", sprite.name, frame);
        }
        Some(sprite)
    }

    pub fn get(&self, name: &str) -> Option<&SpriteDefinition> {
        self.sprites.get(name)
    }

    pub fn animation(&self, name: &str) -> Option<&AnimationDefinition> {
        self.animations.get(name)
    }
}

fn insert_sprite(
    map: &mut BTreeMap<String, SpriteDefinition>,
    name: String,
    sprite: SpriteDefinition,
) -> Result<(), Error> {
    if map.contains_key(&name) {
        return Err(Error::Io(format!("duplicate sprite '{name}'")));
    }
    map.insert(name, sprite);
    Ok(())
}

fn shift_sprite(sprite: &mut SpriteDefinition, by_x: i32, by_y: i32) {
    if by_x == 0 && by_y == 0 {
        return;
    }
    sprite.x += by_x;
    sprite.y += by_y;
    if let Some(positions) = &mut sprite.frame_positions {
        for pos in positions.iter_mut() {
            pos.0 += by_x;
            pos.1 += by_y;
        }
    }
}

fn read_sprite(
    source_name: &str,
    name: &str,
    props: &[(String, Value)],
    image_path: &str,
    image_size: (i32, i32),
    cell: (i32, i32),
    origin: (i32, i32),
    scale: f32,
) -> Result<(SpriteDefinition, i32), Error> {
    let (x, y) = if let Some(v) = get_value(props, "cell") {
        if cell == (0, 0) {
            return Err(Error::Io(format!(
                "{source_name}: sprite '{name}' uses cell, but the image has no cell"
            )));
        }
        let c =
            pair_i32(v).ok_or_else(|| Error::Io(format!("{source_name}: {name}.cell invalid")))?;
        (origin.0 + c.0 * cell.0, origin.1 + c.1 * cell.1)
    } else {
        let x = get_value(props, "x")
            .and_then(number)
            .ok_or_else(|| Error::Io(format!("{source_name}: sprite '{name}' has no x")))?
            as i32;
        let y = get_value(props, "y")
            .and_then(number)
            .ok_or_else(|| Error::Io(format!("{source_name}: sprite '{name}' has no y")))?
            as i32;
        (x, y)
    };

    let width = match get_value(props, "w") {
        Some(v) => number(v).ok_or_else(|| {
            Error::Io(format!("{source_name}: {name}.w must be a number"))
        })? as i32,
        None if image_size.0 > 0 => image_size.0,
        None => {
            return Err(Error::Io(format!(
                "{source_name}: sprite '{name}' has no w"
            )));
        }
    };
    let height = match get_value(props, "h") {
        Some(v) => number(v).ok_or_else(|| {
            Error::Io(format!("{source_name}: {name}.h must be a number"))
        })? as i32,
        None if image_size.1 > 0 => image_size.1,
        None => {
            return Err(Error::Io(format!(
                "{source_name}: sprite '{name}' has no h"
            )));
        }
    };

    let mut frames = 1u32;
    let mut frame_positions: Option<Vec<(i32, i32)>> = None;
    if let Some(v) = get_value(props, "frames") {
        match v {
            Value::Number(n) => frames = (*n as u32).max(1),
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let p = pair_i32(item).ok_or_else(|| {
                        Error::Io(format!("{source_name}: {name}.frames[{i}] invalid"))
                    })?;
                    out.push(p);
                }
                frame_positions = Some(out);
                frames = (frame_positions.as_ref().unwrap().len() as u32 + 1).max(1);
            }
            _ => return Err(Error::Io(format!("{source_name}: {name}.frames invalid"))),
        }
    }

    let step = if let Some(v) = get_value(props, "step") {
        pair_i32(v).ok_or_else(|| Error::Io(format!("{source_name}: {name}.step invalid")))?
    } else {
        (0, 0)
    };
    let sprite_block = match get_value(props, "block") {
        Some(v) => number(v).ok_or_else(|| {
            Error::Io(format!("{source_name}: {name}.block must be a number"))
        })? as i32,
        None => 0,
    };
    let sprite_scale = match get_value(props, "scale") {
        Some(v) => number(v).ok_or_else(|| {
            Error::Io(format!("{source_name}: {name}.scale must be a number"))
        })? as f32,
        None => scale,
    };

    let mut frame_durations = Vec::new();
    if let Some(Value::Array(items)) =
        get_value(props, "durations").or_else(|| get_value(props, "times"))
    {
        for item in items {
            if let Some(n) = number(item) {
                frame_durations.push((n as f32).max(0.001));
            }
        }
    }
    let mut frame_indices = Vec::new();
    if let Some(Value::Array(items)) = get_value(props, "indices") {
        for item in items {
            if let Some(n) = number(item) {
                frame_indices.push((n as isize).max(0) as usize);
            }
        }
        if !frame_indices.is_empty() && frames == 1 {
            frames = frame_indices.len() as u32;
        }
    }
    let direction = match get_value(props, "direction") {
        Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
            "reverse" => crate::AnimationDirection::Reverse,
            "ping_pong" | "pingpong" => crate::AnimationDirection::PingPong,
            "ping_pong_reverse" | "pingpongreverse" => crate::AnimationDirection::PingPongReverse,
            _ => crate::AnimationDirection::Forward,
        },
        _ => crate::AnimationDirection::Forward,
    };
    let repeat = get_value(props, "repeat")
        .and_then(number)
        .map(|n| (n as isize).clamp(0, u16::MAX as isize) as u16)
        .unwrap_or(0);
    let default_time = match get_value(props, "time") {
        Some(v) => number(v).ok_or_else(|| {
            Error::Io(format!("{source_name}: {name}.time must be a number"))
        })? as f32,
        None => {
            if frame_durations.is_empty() {
                0.1
            } else {
                frame_durations.iter().sum::<f32>() / frame_durations.len() as f32
            }
        }
    };

    Ok((
        SpriteDefinition {
            name: name.to_string(),
            image_path: image_path.to_string(),
            x,
            y,
            width,
            height,
            border: edges(props, "border", source_name, name)?,
            content: edges(props, "content", source_name, name)?,
            frames,
            frame_time_seconds: default_time,
            step,
            frame_positions,
            frame_durations,
            frame_indices,
            direction,
            repeat,
            layer: None,
            scale: sprite_scale,
            text_color: get_value(props, "text_color").and_then(vec4),
        },
        sprite_block,
    ))
}

fn normalize_source_virtual_path(base_str: &str, source_name: &str) -> String {
    let norm_src = crate::aseprite::normalize_virtual_path(source_name);
    if base_str.is_empty() || base_str == "." || norm_src.contains('/') || norm_src.contains(':') {
        norm_src
    } else {
        crate::aseprite::join_virtual_path(base_str, &norm_src)
    }
}

fn relative_virtual_path(base: &str, target: &str) -> Option<String> {
    if base.is_empty() || base == "." {
        return Some(target.to_string());
    }
    let base_parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    let target_parts: Vec<&str> = target.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0usize;
    while common < base_parts.len()
        && common < target_parts.len()
        && base_parts[common] == target_parts[common]
    {
        common += 1;
    }
    if common == 0 {
        return None;
    }
    let mut out = Vec::new();
    for _ in common..base_parts.len() {
        out.push("..");
    }
    for &part in &target_parts[common..] {
        out.push(part);
    }
    if out.is_empty() {
        Some(".".to_string())
    } else {
        Some(out.join("/"))
    }
}

fn edges(
    props: &[(String, Value)],
    key: &str,
    source_name: &str,
    name: &str,
) -> Result<[f32; 4], Error> {
    let Some(v) = get_value(props, key) else {
        return Ok([0.0; 4]);
    };
    match v {
        Value::Number(n) => Ok([*n as f32; 4]),
        Value::Vector(v) if v.len() == 2 => Ok([v[0], v[1], v[0], v[1]]),
        Value::Vector(v) if v.len() >= 4 => Ok([v[0], v[1], v[2], v[3]]),
        _ => Err(Error::Io(format!("{source_name}: {name}.{key} invalid"))),
    }
}

fn vec4(v: &Value) -> Option<[f32; 4]> {
    match v {
        Value::Vector(v) if v.len() >= 4 => Some([v[0], v[1], v[2], v[3]]),
        _ => None,
    }
}

fn pair_i32(v: &Value) -> Option<(i32, i32)> {
    match v {
        Value::Number(n) => Some((*n as i32, *n as i32)),
        Value::Vector(v) if v.len() >= 2 => Some((v[0] as i32, v[1] as i32)),
        _ => None,
    }
}

fn get_value<'a>(obj: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    obj.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn get_obj<'a>(obj: &'a [(String, Value)], key: &str) -> Option<&'a [(String, Value)]> {
    match get_value(obj, key)? {
        Value::Object(v) => Some(v),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

fn is_aseprite(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".ase") || p.ends_with(".aseprite")
}
