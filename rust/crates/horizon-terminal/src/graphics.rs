//! Inline terminal graphics: the Kitty graphics protocol (`APC G <keys>;<base64> ST`) and DEC Sixel
//! (`DCS P1;P2;P3 q <data> ST`), decoded with bounds on every dimension and byte, held in a store
//! with a memory budget that drops the least recently used image first. The C#
//! `TerminalInlineGraphics`.
//!
//! The store knows nothing of the grid. The terminal tells it where the cursor is when a picture
//! lands and which rows are gone; whoever paints asks it for [`InlineGraphics::placements`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Biggest width or height of a picture, in pixels.
pub const MAX_DIMENSION: usize = 4096;
/// Most a store holds, in bytes.
pub const MAX_TOTAL_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const SIXEL_PALETTE_SIZE: usize = 256;

// One count for every store there is: a painter that keeps what it made from a picture by its serial,
// or what it saw of a store by its version, can't be fooled by a store made new
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);
static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

/// Pixel or payload format of a stored graphic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicFormat {
    Rgb24,
    Rgba32,
    Png,
}

impl GraphicFormat {
    fn number(self) -> i32 {
        match self {
            Self::Rgb24 => 24,
            Self::Rgba32 => 32,
            Self::Png => 100,
        }
    }
}

/// What processing a Kitty or Sixel sequence came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphicResult {
    pub accepted: bool,
    pub image_id: u32,
    pub placement_id: u32,
    pub error: Option<String>,
    /// What the program that sent it is told (a Kitty status), `None` for silence.
    pub response: Option<String>,
    /// The placement it made, when it made one.
    pub placement: Option<GraphicPlacement>,
    /// Whether the cursor goes on past the picture (Kitty's `C=1` says it stays).
    pub moves_cursor: bool,
}

impl GraphicResult {
    fn ok(image_id: u32, placement_id: u32, response: Option<String>) -> Self {
        Self {
            accepted: true,
            image_id,
            placement_id,
            error: None,
            response,
            placement: None,
            moves_cursor: false,
        }
    }

    fn fail(error: impl Into<String>, response: Option<String>) -> Self {
        Self {
            accepted: false,
            image_id: 0,
            placement_id: 0,
            error: Some(error.into()),
            response,
            placement: None,
            moves_cursor: false,
        }
    }
}

/// A stored picture. Raw RGB/RGBA and Sixel are packed as RGBA8888 in `pixels`; PNG is kept as the
/// validated PNG bytes in `png` for whoever paints to decode.
#[derive(Clone, Debug)]
pub struct GraphicImage {
    pub id: u32,
    /// Unique over the life of the store, so a painter caching by it never shows an image that
    /// has since been replaced under the same id.
    pub serial: u64,
    pub width: usize,
    pub height: usize,
    pub format: GraphicFormat,
    pub pixels: Arc<[u8]>,
    pub png: Arc<[u8]>,
    last_access: u64,
}

impl GraphicImage {
    /// Bytes the picture takes in the store.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.pixels.len() + self.png.len()
    }
}

/// Where a stored picture shows on the grid. `row` is the row of the picture's top as the terminal
/// counts them (see `Terminal::stable_cursor_row`), `column` the cell its left edge is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphicPlacement {
    pub image_id: u32,
    pub placement_id: u32,
    pub column: usize,
    pub row: u64,
    /// Cells it is stretched over, 0 for as many as its pixels take.
    pub columns: usize,
    pub rows: usize,
    /// Pixels from the cell's top left corner it starts at.
    pub offset_x: usize,
    pub offset_y: usize,
    /// The part of the picture shown, in pixels; a zero size is to the edge.
    pub source_x: usize,
    pub source_y: usize,
    pub source_width: usize,
    pub source_height: usize,
    pub z_index: i32,
}

impl GraphicPlacement {
    fn covers(&self, column: usize, row: u64) -> bool {
        let span_columns = self.columns.max(1);
        let span_rows = self.rows.max(1) as u64;
        column >= self.column
            && column < self.column + span_columns
            && row >= self.row
            && row < self.row + span_rows
    }
}

#[derive(Clone, Debug)]
struct KittyParams {
    valid: bool,
    action: char,
    transmission: char,
    delete_target: char,
    more: bool,
    quiet: i32,
    format: GraphicFormat,
    image_id: u32,
    placement_id: u32,
    width: i32,
    height: i32,
    columns: usize,
    rows: usize,
    offset_x: usize,
    offset_y: usize,
    x: usize,
    y: usize,
    source_width: usize,
    source_height: usize,
    z_index: i32,
    stay: bool,
}

impl Default for KittyParams {
    fn default() -> Self {
        Self {
            valid: true,
            action: 't',
            transmission: 'd',
            delete_target: '\0',
            more: false,
            quiet: 0,
            format: GraphicFormat::Rgba32,
            image_id: 0,
            placement_id: 0,
            width: 0,
            height: 0,
            columns: 0,
            rows: 0,
            offset_x: 0,
            offset_y: 0,
            x: 0,
            y: 0,
            source_width: 0,
            source_height: 0,
            z_index: 0,
            stay: false,
        }
    }
}

struct PendingUpload {
    header: KittyParams,
    base64: String,
}

/// Bounds-checked decoder and LRU-bounded store for Kitty and Sixel graphics.
#[derive(Debug)]
pub struct InlineGraphics {
    images: HashMap<u32, GraphicImage>,
    placements: Vec<GraphicPlacement>,
    pending: HashMap<u32, PendingUpload>,
    next_image_id: u32,
    next_placement_id: u32,
    active_chunk: Option<u32>,
    access: u64,
    total: usize,
    max_memory: usize,
    max_dimension: usize,
    /// Goes up whenever the pictures or where they are changed.
    version: u64,
}

impl std::fmt::Debug for PendingUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingUpload")
            .field("image_id", &self.header.image_id)
            .field("base64", &self.base64.len())
            .finish()
    }
}

impl Default for InlineGraphics {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineGraphics {
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(MAX_TOTAL_MEMORY_BYTES, MAX_DIMENSION)
    }

    /// A store with its own caps: `max_memory` in bytes (above 0) and `max_dimension` in pixels
    /// (1 to [`MAX_DIMENSION`]); out of range ones are brought into it.
    #[must_use]
    pub fn with_limits(max_memory: usize, max_dimension: usize) -> Self {
        Self {
            images: HashMap::new(),
            placements: Vec::new(),
            pending: HashMap::new(),
            next_image_id: 1,
            next_placement_id: 1,
            active_chunk: None,
            access: 0,
            total: 0,
            max_memory: max_memory.max(1),
            max_dimension: max_dimension.clamp(1, MAX_DIMENSION),
            version: 0,
        }
    }

    #[must_use]
    pub fn max_memory(&self) -> usize {
        self.max_memory
    }

    #[must_use]
    pub fn max_dimension(&self) -> usize {
        self.max_dimension
    }

    #[must_use]
    pub fn total_memory_bytes(&self) -> usize {
        self.total
    }

    #[must_use]
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    #[must_use]
    pub fn placement_count(&self) -> usize {
        self.placements.len()
    }

    /// Goes up whenever a picture or a placement came or went.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The placements, oldest first, which is the order they are painted in within a z index.
    #[must_use]
    pub fn placements(&self) -> &[GraphicPlacement] {
        &self.placements
    }

    /// Looks up a stored image by id without touching its recency.
    #[must_use]
    pub fn image(&self, id: u32) -> Option<&GraphicImage> {
        self.images.get(&id)
    }

    /// Looks up a stored image and marks it used.
    pub fn touch(&mut self, id: u32) -> Option<&GraphicImage> {
        self.access += 1;
        let access = self.access;
        let image = self.images.get_mut(&id)?;
        image.last_access = access;
        Some(image)
    }

    /// Drops everything: images, placements and uploads in progress.
    pub fn clear(&mut self) {
        if self.images.is_empty() && self.placements.is_empty() && self.pending.is_empty() {
            return;
        }
        self.images.clear();
        self.placements.clear();
        self.pending.clear();
        self.active_chunk = None;
        self.total = 0;
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
    }

    /// Drops the placements that cover a row for which `gone` says so, keeping the images (they
    /// leave by the memory budget).
    pub fn remove_placements_where(&mut self, mut gone: impl FnMut(&GraphicPlacement) -> bool) {
        let before = self.placements.len();
        self.placements.retain(|p| !gone(p));
        if self.placements.len() != before {
            self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Moves every placement to the row `moved` says (and drops the ones it says `None` for).
    pub fn remap_placements(&mut self, mut moved: impl FnMut(&GraphicPlacement) -> Option<u64>) {
        let mut changed = false;
        self.placements
            .retain_mut(|placement| match moved(placement) {
                Some(row) => {
                    if row != placement.row {
                        placement.row = row;
                        changed = true;
                    }
                    true
                }
                None => {
                    changed = true;
                    false
                }
            });
        if changed {
            self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Drops the placements wholly above `first_row`: their rows have left the scrollback.
    pub fn forget_rows_before(&mut self, first_row: u64) {
        self.remove_placements_where(|p| p.row + p.rows.max(1) as u64 <= first_row);
    }

    /* ------------------------------------------------------------------------------------------
     * Kitty
     * -------------------------------------------------------------------------------------- */

    /// Processes a Kitty graphics payload (with or without the `ESC _ G` and `ST` wrappers) for a
    /// cursor at `cursor_column`, `cursor_row`.
    pub fn process_kitty(
        &mut self,
        payload: &str,
        cursor_column: usize,
        cursor_row: u64,
    ) -> GraphicResult {
        let body = strip_kitty_envelope(payload);
        let (header_text, data) = match body.find(';') {
            Some(semi) => (&body[..semi], &body[semi + 1..]),
            None => (body, ""),
        };

        let header = parse_kitty_params(header_text);
        if !header.valid {
            return GraphicResult::fail("Invalid Kitty graphics header.", None);
        }
        match header.action {
            'd' => return self.kitty_delete(&header, cursor_column, cursor_row),
            'p' => return self.kitty_place(&header, cursor_column, cursor_row),
            't' | 'T' => {}
            other => {
                return GraphicResult::fail(
                    format!("Unsupported Kitty graphics action '{other}'."),
                    None,
                );
            }
        }

        // Multi-chunk streaming (m=1 continues, m=0 finalizes)
        if header.more
            || self.active_chunk.is_some()
            || (header.image_id != 0 && self.pending.contains_key(&header.image_id))
        {
            let key = if header.image_id != 0 {
                header.image_id
            } else {
                match self.active_chunk {
                    Some(active) => active,
                    None => self.allocate_image_id(),
                }
            };
            let max_chars = self.max_memory / 3 * 4 + 4096;
            let pending = self.pending.entry(key).or_insert_with(|| PendingUpload {
                header: KittyParams {
                    image_id: key,
                    ..header.clone()
                },
                base64: String::new(),
            });
            if pending.base64.len() + data.len() > max_chars {
                self.pending.remove(&key);
                if self.active_chunk == Some(key) {
                    self.active_chunk = None;
                }
                return kitty_error(&header, key, "ENOSPC: chunked payload exceeds memory cap.");
            }
            pending.base64.push_str(data);

            if header.more {
                self.active_chunk = Some(key);
                return GraphicResult::ok(key, 0, None);
            }
            let Some(done) = self.pending.remove(&key) else {
                return kitty_error(&header, key, "EINVAL: no upload in progress.");
            };
            if self.active_chunk == Some(key) {
                self.active_chunk = None;
            }
            return self.finalize_kitty(&done.header, &done.base64, cursor_column, cursor_row);
        }

        let image_id = if header.image_id != 0 {
            header.image_id
        } else {
            self.allocate_image_id()
        };
        let header = KittyParams { image_id, ..header };
        self.finalize_kitty(&header, data, cursor_column, cursor_row)
    }

    fn finalize_kitty(
        &mut self,
        header: &KittyParams,
        base64: &str,
        cursor_column: usize,
        cursor_row: u64,
    ) -> GraphicResult {
        if header.transmission != 'd' {
            return kitty_error(
                header,
                header.image_id,
                &format!(
                    "ENOTSUP: unsupported transmission medium '{}'.",
                    header.transmission
                ),
            );
        }
        let Some(raw) = crate::base64_decode(base64) else {
            return kitty_error(
                header,
                header.image_id,
                "EINVAL: invalid base64 image payload.",
            );
        };

        let built = match header.format {
            GraphicFormat::Rgba32 | GraphicFormat::Rgb24 => self.build_raw(header, raw),
            GraphicFormat::Png => self.build_png(header, raw),
        };
        let image = match built {
            Ok(image) => image,
            Err(error) => return kitty_error(header, header.image_id, &error),
        };
        let id = image.id;
        if let Err(error) = self.store(image) {
            return kitty_error(header, header.image_id, &error);
        }

        let mut placement_id = 0;
        if header.action == 'T' {
            placement_id = if header.placement_id != 0 {
                header.placement_id
            } else {
                self.allocate_placement_id()
            };
            let placement = build_placement(header, id, placement_id, cursor_column, cursor_row);
            self.add_or_replace_placement(placement);
            let mut result =
                GraphicResult::ok(id, placement_id, kitty_ok(header, id, placement_id));
            result.placement = Some(placement);
            result.moves_cursor = !header.stay;
            return result;
        }
        GraphicResult::ok(id, placement_id, kitty_ok(header, id, placement_id))
    }

    fn kitty_place(
        &mut self,
        header: &KittyParams,
        cursor_column: usize,
        cursor_row: u64,
    ) -> GraphicResult {
        if header.image_id == 0 || self.touch(header.image_id).is_none() {
            return kitty_error(header, header.image_id, "ENOENT: image not found.");
        }
        let placement_id = if header.placement_id != 0 {
            header.placement_id
        } else {
            self.allocate_placement_id()
        };
        let placement = build_placement(
            header,
            header.image_id,
            placement_id,
            cursor_column,
            cursor_row,
        );
        self.add_or_replace_placement(placement);
        let mut result = GraphicResult::ok(
            header.image_id,
            placement_id,
            kitty_ok(header, header.image_id, placement_id),
        );
        result.placement = Some(placement);
        result.moves_cursor = !header.stay;
        result
    }

    fn kitty_delete(
        &mut self,
        header: &KittyParams,
        cursor_column: usize,
        cursor_row: u64,
    ) -> GraphicResult {
        let target = if header.delete_target == '\0' {
            'a'
        } else {
            header.delete_target
        };
        let free_images = target.is_ascii_uppercase();
        match target.to_ascii_lowercase() {
            'a' => {
                if !self.placements.is_empty() {
                    self.placements.clear();
                    self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
                }
                if free_images {
                    self.images.clear();
                    self.total = 0;
                }
            }
            'i' => {
                if header.image_id == 0 {
                    return kitty_error(header, 0, "EINVAL: delete by id requires i=.");
                }
                self.remove_placements_where(|p| p.image_id == header.image_id);
                if free_images {
                    self.remove_image(header.image_id);
                }
            }
            'p' => {
                if header.image_id == 0 {
                    return kitty_error(header, 0, "EINVAL: delete by placement requires i=.");
                }
                self.remove_placements_where(|p| {
                    p.image_id == header.image_id && p.placement_id == header.placement_id
                });
                if free_images
                    && !self
                        .placements
                        .iter()
                        .any(|p| p.image_id == header.image_id)
                {
                    self.remove_image(header.image_id);
                }
            }
            'c' => self.remove_where_freeing(free_images, |p| p.covers(cursor_column, cursor_row)),
            'x' => self.remove_where_freeing(free_images, |p| {
                header.x >= p.column && header.x < p.column + p.columns.max(1)
            }),
            'y' => self.remove_where_freeing(free_images, |p| {
                (header.y as u64) >= p.row && (header.y as u64) < p.row + p.rows.max(1) as u64
            }),
            'z' => self.remove_where_freeing(free_images, |p| p.z_index == header.z_index),
            _ => {
                return kitty_error(
                    header,
                    header.image_id,
                    &format!("EINVAL: unsupported delete target '{target}'."),
                );
            }
        }
        GraphicResult::ok(header.image_id, header.placement_id, None)
    }

    fn remove_where_freeing(
        &mut self,
        free_images: bool,
        matches: impl Fn(&GraphicPlacement) -> bool,
    ) {
        if !free_images {
            self.remove_placements_where(|p| matches(p));
            return;
        }
        let mut affected = HashSet::new();
        self.remove_placements_where(|p| {
            let gone = matches(p);
            if gone {
                affected.insert(p.image_id);
            }
            gone
        });
        for id in affected {
            if !self.placements.iter().any(|p| p.image_id == id) {
                self.remove_image(id);
            }
        }
    }

    fn build_raw(&mut self, header: &KittyParams, raw: Vec<u8>) -> Result<GraphicImage, String> {
        let (width, height) = (header.width, header.height);
        if width <= 0 || height <= 0 {
            return Err(
                "EINVAL: raw pixel formats require positive s= and v= dimensions.".to_string(),
            );
        }
        let (width, height) = (width as usize, height as usize);
        if width > self.max_dimension || height > self.max_dimension {
            return Err(format!(
                "EINVAL: dimensions {width}x{height} exceed limit {0}x{0}.",
                self.max_dimension
            ));
        }
        let channels = if header.format == GraphicFormat::Rgb24 {
            3
        } else {
            4
        };
        let expected = width * height * channels;
        let rgba_bytes = width * height * 4;
        if rgba_bytes > self.max_memory {
            return Err("ENOSPC: decoded pixel buffer exceeds memory cap.".to_string());
        }
        if raw.len() != expected {
            return Err(format!(
                "EINVAL: expected {expected} pixel bytes for {width}x{height} f={}, got {}.",
                header.format.number(),
                raw.len()
            ));
        }
        let rgba = if channels == 4 {
            raw
        } else {
            let mut rgba = Vec::with_capacity(rgba_bytes);
            for pixel in raw.chunks_exact(3) {
                rgba.extend_from_slice(pixel);
                rgba.push(255);
            }
            rgba
        };
        Ok(self.image_of(
            header.image_id,
            width,
            height,
            header.format,
            rgba,
            Vec::new(),
        ))
    }

    fn build_png(&mut self, header: &KittyParams, raw: Vec<u8>) -> Result<GraphicImage, String> {
        if raw.len() < 24 || !has_png_header(&raw) {
            return Err("EINVAL: invalid PNG signature or truncated IHDR.".to_string());
        }
        if raw.len() > self.max_memory {
            return Err("ENOSPC: PNG payload exceeds memory cap.".to_string());
        }
        let png_width = i32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let png_height = i32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let limit = self.max_dimension as i32;
        if png_width <= 0 || png_height <= 0 || png_width > limit || png_height > limit {
            return Err(format!(
                "EINVAL: PNG dimensions {png_width}x{png_height} outside 1..{limit}."
            ));
        }
        let width = if header.width > 0 {
            header.width
        } else {
            png_width
        };
        let height = if header.height > 0 {
            header.height
        } else {
            png_height
        };
        if width > limit || height > limit {
            return Err(format!(
                "EINVAL: requested dimensions {width}x{height} exceed limit {limit}."
            ));
        }
        Ok(self.image_of(
            header.image_id,
            width as usize,
            height as usize,
            GraphicFormat::Png,
            Vec::new(),
            raw,
        ))
    }

    fn image_of(
        &mut self,
        id: u32,
        width: usize,
        height: usize,
        format: GraphicFormat,
        pixels: Vec<u8>,
        png: Vec<u8>,
    ) -> GraphicImage {
        let serial = NEXT_SERIAL.fetch_add(1, Ordering::Relaxed);
        GraphicImage {
            id,
            serial,
            width,
            height,
            format,
            pixels: pixels.into(),
            png: png.into(),
            last_access: 0,
        }
    }

    /* ------------------------------------------------------------------------------------------
     * Sixel
     * -------------------------------------------------------------------------------------- */

    /// Decodes a Sixel body (what comes after the final `q`) into an RGBA image without storing it.
    /// `background_mode` is P2: 0 or 1 leaves unset pixels transparent, 2 fills them with colour
    /// register 0.
    pub fn decode_sixel(
        &mut self,
        body: &[u8],
        background_mode: i32,
        image_id: u32,
    ) -> Result<GraphicImage, String> {
        let (width, height, pixels) =
            decode_sixel_pixels(body, background_mode, self.max_dimension, self.max_memory)?;
        Ok(self.image_of(
            image_id,
            width,
            height,
            GraphicFormat::Rgba32,
            pixels,
            Vec::new(),
        ))
    }

    /// Processes a Sixel body (or a full `DCS ... q ... ST`) and places the picture at the cursor.
    /// `cell_columns` and `cell_rows` stretch it over cells, 0 for its own size.
    pub fn process_sixel(
        &mut self,
        sequence_or_body: &[u8],
        cursor_column: usize,
        cursor_row: u64,
        background_mode: i32,
        cell_columns: usize,
        cell_rows: usize,
    ) -> GraphicResult {
        let mut background_mode = background_mode;
        let body = extract_sixel_body(sequence_or_body, &mut background_mode);
        let id = self.allocate_image_id();
        let image = match self.decode_sixel(body, background_mode, id) {
            Ok(image) => image,
            Err(error) => return GraphicResult::fail(error, None),
        };
        if let Err(error) = self.store(image) {
            return GraphicResult::fail(error, None);
        }
        let placement_id = self.allocate_placement_id();
        let placement = GraphicPlacement {
            image_id: id,
            placement_id,
            column: cursor_column,
            row: cursor_row,
            columns: cell_columns,
            rows: cell_rows,
            offset_x: 0,
            offset_y: 0,
            source_x: 0,
            source_y: 0,
            source_width: 0,
            source_height: 0,
            z_index: 0,
        };
        self.placements.push(placement);
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        let mut result = GraphicResult::ok(id, placement_id, None);
        result.placement = Some(placement);
        result.moves_cursor = true;
        result
    }

    /* ------------------------------------------------------------------------------------------
     * The store
     * -------------------------------------------------------------------------------------- */

    fn store(&mut self, mut image: GraphicImage) -> Result<(), String> {
        let incoming = image.memory_bytes();
        if incoming > self.max_memory {
            return Err(format!(
                "Image size ({incoming} bytes) exceeds maximum cache budget ({} bytes).",
                self.max_memory
            ));
        }
        if let Some(existing) = self.images.remove(&image.id) {
            self.total -= existing.memory_bytes();
            let id = image.id;
            self.remove_placements_where(|p| p.image_id == id);
        }
        while self.total + incoming > self.max_memory && !self.images.is_empty() {
            self.evict_least_recently_used();
        }
        if self.total + incoming > self.max_memory {
            return Err("Insufficient graphic cache memory after eviction.".to_string());
        }
        self.access += 1;
        image.last_access = self.access;
        self.total += incoming;
        self.images.insert(image.id, image);
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn evict_least_recently_used(&mut self) {
        let victim = self
            .images
            .values()
            .min_by_key(|image| image.last_access)
            .map(|image| image.id);
        if let Some(id) = victim {
            self.remove_image(id);
        }
    }

    fn remove_image(&mut self, id: u32) {
        if let Some(removed) = self.images.remove(&id) {
            self.total -= removed.memory_bytes();
            self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        self.remove_placements_where(|p| p.image_id == id);
    }

    fn add_or_replace_placement(&mut self, placement: GraphicPlacement) {
        self.placements.retain(|p| {
            !(p.image_id == placement.image_id && p.placement_id == placement.placement_id)
        });
        self.placements.push(placement);
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
    }

    fn allocate_image_id(&mut self) -> u32 {
        while self.next_image_id == 0
            || self.images.contains_key(&self.next_image_id)
            || self.pending.contains_key(&self.next_image_id)
        {
            self.next_image_id = self.next_image_id.wrapping_add(1);
        }
        let id = self.next_image_id;
        self.next_image_id = self.next_image_id.wrapping_add(1);
        id
    }

    fn allocate_placement_id(&mut self) -> u32 {
        if self.next_placement_id == 0 {
            self.next_placement_id = 1;
        }
        let id = self.next_placement_id;
        self.next_placement_id = self.next_placement_id.wrapping_add(1);
        id
    }
}

/// The cells a placement covers, as (columns, rows), for a cell of `cell_width` x `cell_height` pixels:
/// what it asked for, the other worked out from the picture's shape when only one was, and else as
/// many as the shown part of the picture takes.
#[must_use]
pub fn placement_extent(
    placement: &GraphicPlacement,
    image_width: usize,
    image_height: usize,
    cell_width: f32,
    cell_height: f32,
) -> (usize, usize) {
    let cell_width = cell_width.max(1.0);
    let cell_height = cell_height.max(1.0);
    let shown_width = if placement.source_width > 0 {
        placement
            .source_width
            .min(image_width.saturating_sub(placement.source_x).max(1))
    } else {
        image_width.saturating_sub(placement.source_x).max(1)
    } as f32;
    let shown_height = if placement.source_height > 0 {
        placement
            .source_height
            .min(image_height.saturating_sub(placement.source_y).max(1))
    } else {
        image_height.saturating_sub(placement.source_y).max(1)
    } as f32;
    let cells = |pixels: f32, cell: f32| ((pixels / cell).ceil() as usize).max(1);
    match (placement.columns, placement.rows) {
        (0, 0) => (
            cells(shown_width + placement.offset_x as f32, cell_width),
            cells(shown_height + placement.offset_y as f32, cell_height),
        ),
        (columns, 0) => (
            columns,
            cells(
                columns as f32 * cell_width * shown_height / shown_width,
                cell_height,
            ),
        ),
        (0, rows) => (
            cells(
                rows as f32 * cell_height * shown_width / shown_height,
                cell_width,
            ),
            rows,
        ),
        (columns, rows) => (columns, rows),
    }
}

fn build_placement(
    header: &KittyParams,
    image_id: u32,
    placement_id: u32,
    cursor_column: usize,
    cursor_row: u64,
) -> GraphicPlacement {
    GraphicPlacement {
        image_id,
        placement_id,
        column: cursor_column,
        row: cursor_row,
        columns: header.columns,
        rows: header.rows,
        offset_x: header.offset_x,
        offset_y: header.offset_y,
        source_x: header.x,
        source_y: header.y,
        source_width: header.source_width,
        source_height: header.source_height,
        z_index: header.z_index,
    }
}

fn strip_kitty_envelope(raw: &str) -> &str {
    let mut span = raw.trim();
    if let Some(rest) = span.strip_prefix("\u{1b}_") {
        span = rest;
    } else if let Some(rest) = span.strip_prefix('\u{9f}') {
        span = rest;
    }
    if let Some(rest) = span.strip_suffix("\u{1b}\\") {
        span = rest;
    } else if let Some(rest) = span.strip_suffix('\u{9c}') {
        span = rest;
    }
    span.strip_prefix('G').unwrap_or(span)
}

fn parse_int(text: &str) -> i32 {
    text.parse().unwrap_or(-1)
}

fn parse_size(text: &str) -> usize {
    parse_int(text).max(0) as usize
}

fn parse_kitty_params(header: &str) -> KittyParams {
    let mut result = KittyParams::default();
    for token in header.split(',') {
        if token.is_empty() {
            continue;
        }
        let bytes = token.as_bytes();
        if bytes.len() < 3 || bytes[1] != b'=' || !token.is_char_boundary(2) {
            result.valid = false;
            return result;
        }
        let key = bytes[0] as char;
        let value = &token[2..];
        let first = value.chars().next().unwrap_or('\0');
        match key {
            'a' => result.action = first,
            't' => result.transmission = first,
            'd' => result.delete_target = first,
            'm' => result.more = parse_int(value) != 0,
            'q' => result.quiet = parse_int(value),
            'f' => {
                result.format = match parse_int(value) {
                    24 => GraphicFormat::Rgb24,
                    32 => GraphicFormat::Rgba32,
                    100 => GraphicFormat::Png,
                    _ => {
                        result.valid = false;
                        return result;
                    }
                };
            }
            'i' => result.image_id = value.parse().unwrap_or(0),
            'p' => result.placement_id = value.parse().unwrap_or(0),
            's' => result.width = parse_int(value),
            'v' => result.height = parse_int(value),
            'c' => result.columns = parse_size(value),
            'r' => result.rows = parse_size(value),
            'X' => result.offset_x = parse_size(value),
            'Y' => result.offset_y = parse_size(value),
            'x' => result.x = parse_size(value),
            'y' => result.y = parse_size(value),
            'w' => result.source_width = parse_size(value),
            'h' => result.source_height = parse_size(value),
            'z' => result.z_index = parse_int(value),
            'C' => result.stay = parse_int(value) == 1,
            _ => {}
        }
    }
    result
}

fn has_png_header(data: &[u8]) -> bool {
    data.len() >= 24
        && data[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        && &data[12..16] == b"IHDR"
}

fn kitty_ok(header: &KittyParams, image_id: u32, placement_id: u32) -> Option<String> {
    if header.quiet >= 1 {
        return None;
    }
    Some(if placement_id != 0 {
        format!("\u{1b}_Gi={image_id},p={placement_id};OK\u{1b}\\")
    } else {
        format!("\u{1b}_Gi={image_id};OK\u{1b}\\")
    })
}

fn kitty_error(header: &KittyParams, image_id: u32, message: &str) -> GraphicResult {
    let response = if header.quiet >= 2 {
        None
    } else if image_id != 0 {
        Some(format!("\u{1b}_Gi={image_id};{message}\u{1b}\\"))
    } else {
        Some(format!("\u{1b}_G;{message}\u{1b}\\"))
    };
    GraphicResult::fail(message, response)
}

/* ----------------------------------------------------------------------------------------------
 * Sixel decoding
 * -------------------------------------------------------------------------------------------- */

fn extract_sixel_body<'a>(input: &'a [u8], background_mode: &mut i32) -> &'a [u8] {
    let mut span = input;
    if span.len() >= 2 && span[0] == 0x1B && span[1] == b'P' {
        span = &span[2..];
    } else if !span.is_empty() && span[0] == 0x90 {
        span = &span[1..];
    } else {
        return span;
    }
    if span.len() >= 2 && span[span.len() - 2] == 0x1B && span[span.len() - 1] == b'\\' {
        span = &span[..span.len() - 2];
    } else if span.last() == Some(&0x9C) {
        span = &span[..span.len() - 1];
    }
    let Some(q) = span.iter().position(|&b| b == b'q') else {
        return span;
    };
    let params = &span[..q];
    if let Some(semi) = params.iter().position(|&b| b == b';') {
        let rest = &params[semi + 1..];
        let second = rest
            .iter()
            .position(|&b| b == b';')
            .map_or(rest, |s| &rest[..s]);
        if !second.is_empty() && second.iter().all(u8::is_ascii_digit) {
            let value = second.iter().fold(0i32, |acc, &d| {
                acc.saturating_mul(10).saturating_add(i32::from(d - b'0'))
            });
            *background_mode = value;
        }
    }
    &span[q + 1..]
}

fn read_int(body: &[u8], index: &mut usize) -> i32 {
    let start = *index;
    let mut value = 0i32;
    while *index < body.len() && body[*index].is_ascii_digit() {
        value = (value * 10 + i32::from(body[*index] - b'0')).min(1_000_000);
        *index += 1;
    }
    if *index == start { 0 } else { value }
}

fn skip_semicolon(body: &[u8], index: &mut usize) {
    if *index < body.len() && body[*index] == b';' {
        *index += 1;
    }
}

fn pack_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16) | (u32::from(a) << 24)
}

fn pack_rgba_percent(r: i32, g: i32, b: i32) -> u32 {
    let channel = |pct: i32| ((pct.saturating_mul(255) + 50) / 100).clamp(0, 255) as u8;
    pack_rgba(channel(r), channel(g), channel(b), 255)
}

fn hls_channel(m1: f32, m2: f32, hue: f32) -> f32 {
    let hue = hue.rem_euclid(360.0);
    if hue < 60.0 {
        m1 + (m2 - m1) * hue / 60.0
    } else if hue < 180.0 {
        m2
    } else if hue < 240.0 {
        m1 + (m2 - m1) * (240.0 - hue) / 60.0
    } else {
        m1
    }
}

fn pack_hls(hue_deg: i32, light_pct: i32, sat_pct: i32) -> u32 {
    let l = (light_pct as f32 / 100.0).clamp(0.0, 1.0);
    let s = (sat_pct as f32 / 100.0).clamp(0.0, 1.0);
    let h = (hue_deg % 360 + 360) as f32 % 360.0;
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    if s <= 0.0 {
        let gray = byte(l);
        return pack_rgba(gray, gray, gray, 255);
    }
    // DEC Sixel HLS places blue at 0 degrees, red at 120, green at 240
    let hue = (h + 240.0) % 360.0;
    let m2 = if l <= 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let m1 = 2.0 * l - m2;
    pack_rgba(
        byte(hls_channel(m1, m2, hue + 120.0)),
        byte(hls_channel(m1, m2, hue)),
        byte(hls_channel(m1, m2, hue - 120.0)),
        255,
    )
}

fn default_sixel_palette() -> [u32; SIXEL_PALETTE_SIZE] {
    // The VT340's sixteen, repeated through the rest of the registers
    let vt340 = [
        pack_rgba_percent(0, 0, 0),
        pack_rgba_percent(20, 20, 80),
        pack_rgba_percent(80, 13, 13),
        pack_rgba_percent(20, 80, 20),
        pack_rgba_percent(80, 20, 80),
        pack_rgba_percent(20, 80, 80),
        pack_rgba_percent(80, 80, 20),
        pack_rgba_percent(53, 53, 53),
        pack_rgba_percent(26, 26, 26),
        pack_rgba_percent(33, 33, 60),
        pack_rgba_percent(60, 26, 26),
        pack_rgba_percent(33, 60, 33),
        pack_rgba_percent(60, 33, 60),
        pack_rgba_percent(33, 60, 60),
        pack_rgba_percent(60, 60, 33),
        pack_rgba_percent(80, 80, 80),
    ];
    std::array::from_fn(|i| vt340[i % vt340.len()])
}

fn bits_height(band_y: usize, bits: i32, max_dimension: usize) -> Result<usize, String> {
    if bits == 0 {
        return Ok(max_dimension.min(band_y + 6));
    }
    let high = 31 - bits.leading_zeros() as usize;
    let y = band_y + high + 1;
    if y > max_dimension {
        return Err(format!("Sixel height {y} exceeds limit {max_dimension}."));
    }
    Ok(y)
}

/// Reads a Sixel body into (width, height, RGBA): a first pass finds the exact bounds, rejecting
/// anything over the limits before a pixel is allocated, a second plots.
fn decode_sixel_pixels(
    body: &[u8],
    background_mode: i32,
    max_dimension: usize,
    max_memory: usize,
) -> Result<(usize, usize, Vec<u8>), String> {
    let mut palette = default_sixel_palette();
    let (mut x, mut band_y) = (0usize, 0usize);
    let (mut declared_width, mut declared_height) = (0usize, 0usize);
    let (mut max_x, mut max_y) = (0usize, 0usize);

    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        match b {
            b'"' => {
                i += 1;
                let _pan = read_int(body, &mut i);
                skip_semicolon(body, &mut i);
                let _pad = read_int(body, &mut i);
                skip_semicolon(body, &mut i);
                let ph = read_int(body, &mut i) as usize;
                skip_semicolon(body, &mut i);
                let pv = read_int(body, &mut i) as usize;
                if ph > max_dimension || pv > max_dimension {
                    return Err(format!(
                        "Sixel raster dimensions {ph}x{pv} exceed limit {max_dimension}x{max_dimension}."
                    ));
                }
                declared_width = declared_width.max(ph);
                declared_height = declared_height.max(pv);
            }
            b'#' => {
                i += 1;
                let _ = read_int(body, &mut i);
                while i < body.len() && (body[i] == b';' || body[i].is_ascii_digit()) {
                    i += 1;
                }
            }
            b'!' => {
                i += 1;
                let count = read_int(body, &mut i).max(1) as usize;
                if i < body.len() && (b'?'..=b'~').contains(&body[i]) {
                    let sixel = body[i];
                    i += 1;
                    if x + count > max_dimension {
                        return Err(format!(
                            "Sixel width {} exceeds limit {max_dimension}.",
                            x + count
                        ));
                    }
                    max_y = max_y.max(bits_height(band_y, i32::from(sixel) - 63, max_dimension)?);
                    x += count;
                    max_x = max_x.max(x);
                }
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                x = 0;
                band_y += 6;
                if band_y > max_dimension {
                    return Err(format!(
                        "Sixel height {band_y} exceeds limit {max_dimension}."
                    ));
                }
                i += 1;
            }
            b'?'..=b'~' => {
                if x + 1 > max_dimension {
                    return Err(format!(
                        "Sixel width {} exceeds limit {max_dimension}.",
                        x + 1
                    ));
                }
                max_y = max_y.max(bits_height(band_y, i32::from(b) - 63, max_dimension)?);
                x += 1;
                max_x = max_x.max(x);
                i += 1;
            }
            _ => i += 1,
        }
    }

    let width = declared_width.max(max_x);
    let height = declared_height.max(max_y);
    if width == 0 || height == 0 {
        return Err("Sixel sequence produced an empty image.".to_string());
    }
    if width > max_dimension || height > max_dimension {
        return Err(format!(
            "Sixel dimensions {width}x{height} exceed limit {max_dimension}x{max_dimension}."
        ));
    }
    let pixel_bytes = width * height * 4;
    if pixel_bytes > max_memory {
        return Err("Sixel decoded pixel buffer exceeds memory cap.".to_string());
    }

    let mut pixels = vec![0u8; pixel_bytes];
    if background_mode == 2 {
        let bg = palette[0].to_le_bytes();
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&bg);
        }
    }

    let (mut x, mut band_y, mut active) = (0usize, 0usize, 0usize);
    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        match b {
            b'"' => {
                i += 1;
                for _ in 0..3 {
                    let _ = read_int(body, &mut i);
                    skip_semicolon(body, &mut i);
                }
                let _ = read_int(body, &mut i);
            }
            b'#' => {
                i += 1;
                active = read_int(body, &mut i) as usize % SIXEL_PALETTE_SIZE;
                if i < body.len() && body[i] == b';' {
                    i += 1;
                    let space = read_int(body, &mut i);
                    skip_semicolon(body, &mut i);
                    let c1 = read_int(body, &mut i);
                    skip_semicolon(body, &mut i);
                    let c2 = read_int(body, &mut i);
                    skip_semicolon(body, &mut i);
                    let c3 = read_int(body, &mut i);
                    match space {
                        2 => palette[active] = pack_rgba_percent(c1, c2, c3),
                        1 => palette[active] = pack_hls(c1, c2, c3),
                        _ => {}
                    }
                }
            }
            b'!' => {
                i += 1;
                let count = read_int(body, &mut i).max(1) as usize;
                if i < body.len() && (b'?'..=b'~').contains(&body[i]) {
                    let bits = i32::from(body[i]) - 63;
                    i += 1;
                    for _ in 0..count {
                        plot_column(&mut pixels, width, height, x, band_y, bits, palette[active]);
                        x += 1;
                    }
                }
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                x = 0;
                band_y += 6;
                i += 1;
            }
            b'?'..=b'~' => {
                plot_column(
                    &mut pixels,
                    width,
                    height,
                    x,
                    band_y,
                    i32::from(b) - 63,
                    palette[active],
                );
                x += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    Ok((width, height, pixels))
}

fn plot_column(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x: usize,
    band_y: usize,
    bits: i32,
    rgba: u32,
) {
    if bits == 0 || x >= width {
        return;
    }
    let color = rgba.to_le_bytes();
    for bit in 0..6 {
        if bits & (1 << bit) == 0 {
            continue;
        }
        let y = band_y + bit;
        if y >= height {
            continue;
        }
        let offset = (y * width + x) * 4;
        pixels[offset..offset + 4].copy_from_slice(&color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn rgba_transmit_and_place() {
        let mut store = InlineGraphics::new();
        let payload = format!(
            "a=T,f=32,s=2,v=1,i=7,c=4,r=2;{}",
            b64(&[1, 2, 3, 4, 5, 6, 7, 8])
        );
        let result = store.process_kitty(&payload, 3, 5);
        assert!(result.accepted, "{:?}", result.error);
        assert_eq!(result.image_id, 7);
        assert_eq!(
            result.response.as_deref(),
            Some("\u{1b}_Gi=7,p=1;OK\u{1b}\\")
        );
        let placement = store.placements()[0];
        assert_eq!(
            (
                placement.column,
                placement.row,
                placement.columns,
                placement.rows
            ),
            (3, 5, 4, 2)
        );
        assert_eq!(&*store.image(7).unwrap().pixels, &[1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn rgb_is_widened() {
        let mut store = InlineGraphics::new();
        let result = store.process_kitty(
            &format!("a=t,f=24,s=2,v=1,i=3;{}", b64(&[9, 8, 7, 6, 5, 4])),
            0,
            0,
        );
        assert!(result.accepted);
        assert_eq!(
            &*store.image(3).unwrap().pixels,
            &[9, 8, 7, 255, 6, 5, 4, 255]
        );
        assert_eq!(store.placement_count(), 0);
    }

    #[test]
    fn chunks_join() {
        let mut store = InlineGraphics::new();
        let data = b64(&[0u8; 16]);
        let (a, rest) = data.split_at(8);
        let (b, c) = rest.split_at(8);
        assert!(
            store
                .process_kitty(&format!("a=T,f=32,s=2,v=2,i=21,m=1;{a}"), 2, 4)
                .accepted
        );
        assert!(store.process_kitty(&format!("m=1;{b}"), 0, 0).accepted);
        let done = store.process_kitty(&format!("m=0;{c}"), 2, 4);
        assert!(done.accepted, "{:?}", done.error);
        assert_eq!(store.image(21).unwrap().width, 2);
        assert_eq!(store.placement_count(), 1);
    }

    #[test]
    fn oversize_is_refused() {
        let mut store = InlineGraphics::new();
        let result = store.process_kitty("a=t,f=32,s=4097,v=1;", 0, 0);
        assert!(!result.accepted);
        assert!(result.error.unwrap().contains("exceed"));
    }

    #[test]
    fn lru_keeps_the_budget() {
        let mut store = InlineGraphics::with_limits(40, 16);
        let px = b64(&[0u8; 16]);
        for id in 1..=3 {
            assert!(
                store
                    .process_kitty(&format!("a=t,f=32,s=2,v=2,i={id};{px}"), 0, 0)
                    .accepted
            );
        }
        assert!(store.total_memory_bytes() <= 40);
        assert!(store.image(1).is_none() && store.image(3).is_some());
    }

    #[test]
    fn deletes_by_cell_and_id() {
        let mut store = InlineGraphics::new();
        let px = b64(&[0u8; 4]);
        store.process_kitty(&format!("a=t,f=32,s=1,v=1,i=1;{px}"), 0, 0);
        store.process_kitty(&format!("a=T,f=32,s=1,v=1,i=2,c=2,r=2;{px}"), 10, 10);
        store.process_kitty("a=p,i=1,c=2,r=1", 0, 0);
        assert_eq!(store.placement_count(), 2);
        assert!(store.process_kitty("a=d,d=C", 11, 11).accepted);
        assert!(store.image(2).is_none() && store.image(1).is_some());
        assert!(store.process_kitty("a=d,d=i,i=1", 0, 0).accepted);
        assert_eq!(store.placement_count(), 0);
        assert!(store.image(1).is_some());
        assert!(!store.process_kitty("a=p,i=9", 0, 0).accepted);
    }

    #[test]
    fn png_header_is_checked_and_kept() {
        let mut png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&3i32.to_be_bytes());
        png.extend_from_slice(&2i32.to_be_bytes());
        let mut store = InlineGraphics::new();
        let result = store.process_kitty(&format!("a=T,f=100,i=15;{}", b64(&png)), 1, 2);
        assert!(result.accepted, "{:?}", result.error);
        let image = store.image(15).unwrap();
        assert_eq!(
            (image.width, image.height, image.format),
            (3, 2, GraphicFormat::Png)
        );
        assert!(
            !store
                .process_kitty(&format!("a=t,f=100,i=16;{}", b64(&[1, 2, 3])), 0, 0)
                .accepted
        );
    }

    #[test]
    fn sixel_plots_columns() {
        let mut store = InlineGraphics::new();
        // two red columns, six pixels high, then one blank column of the next band
        let result = store.process_sixel(b"#1;2;100;0;0#1~~", 0, 0, 0, 0, 0);
        assert!(result.accepted, "{:?}", result.error);
        let image = store.image(result.image_id).unwrap();
        assert_eq!((image.width, image.height), (2, 6));
        assert_eq!(&image.pixels[..4], &[255, 0, 0, 255]);
        assert_eq!(&image.pixels[(5 * 2 + 1) * 4..][..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn sixel_over_the_limit_is_refused() {
        let mut store = InlineGraphics::with_limits(1 << 20, 8);
        assert!(!store.process_sixel(b"!100~", 0, 0, 0, 0, 0).accepted);
        assert!(!store.process_sixel(b"\"1;1;9;1", 0, 0, 0, 0, 0).accepted);
    }

    #[test]
    fn rows_leaving_the_scrollback_drop_their_placements() {
        let mut store = InlineGraphics::new();
        store.process_kitty(
            &format!("a=T,f=32,s=1,v=1,i=1,r=2;{}", b64(&[0u8; 4])),
            0,
            3,
        );
        store.forget_rows_before(5);
        assert_eq!(store.placement_count(), 0);
    }
}
