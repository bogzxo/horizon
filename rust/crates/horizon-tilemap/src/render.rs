use glam::{Affine2, Mat2, Vec2};

use horizon_graphics::{Canvas, Color, Image, Rect};

use crate::image_range::ImageRange;
use crate::map::{TileFlip, TileMap, TileMapLayer, TileMapLayerKind};

/// Resolves/caches an image by path for tile drawing.
pub trait TileImageResolver {
    fn resolve(&mut self, path: &str) -> Option<Image>;
    fn surface_map(&self, _path: &str) -> Option<&Image> {
        None
    }
}

impl<F> TileImageResolver for F
where
    F: FnMut(&str) -> Option<Image>,
{
    fn resolve(&mut self, path: &str) -> Option<Image> {
        self(path)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TileDrawOptions {
    pub view: Option<Rect>,
    pub opacity: f32,
    /// `None` draws all layers, `Some(false)` skips foreground layers, `Some(true)` draws foreground only.
    pub foreground: Option<bool>,
    /// Override animation clock in seconds (`None` uses `TileMap::time`).
    pub elapsed_seconds: Option<f32>,
    /// Camera eye center for parallax (`None` uses `view.center()`, or `map.parallax_origin` if unculled).
    pub camera_center: Option<Vec2>,
    /// Ambient light tint applied to non-emissive layers (`emissive` blends toward white).
    pub ambient_tint: Color,
    /// When `true`, draws only layers with `emissive > 0` scaled by their `emissive` weight.
    pub emissive_only: bool,
}

impl Default for TileDrawOptions {
    fn default() -> Self {
        Self {
            view: None,
            opacity: 1.0,
            foreground: None,
            elapsed_seconds: None,
            camera_center: None,
            ambient_tint: Color::WHITE,
            emissive_only: false,
        }
    }
}

impl TileDrawOptions {
    pub fn with_view(mut self, view: Rect) -> Self {
        self.view = Some(view);
        self
    }

    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn with_foreground(mut self, foreground: Option<bool>) -> Self {
        self.foreground = foreground;
        self
    }

    pub fn with_elapsed_seconds(mut self, seconds: f32) -> Self {
        self.elapsed_seconds = Some(seconds);
        self
    }

    pub fn with_camera_center(mut self, center: Vec2) -> Self {
        self.camera_center = Some(center);
        self
    }

    pub fn with_ambient_tint(mut self, ambient: Color) -> Self {
        self.ambient_tint = ambient;
        self
    }

    pub fn with_emissive_only(mut self, emissive_only: bool) -> Self {
        self.emissive_only = emissive_only;
        self
    }
}

impl TileMap {
    /// Draw visible tile/image/object-tile layers into a canvas with parallax, scroll drift,
    /// foreground filtering, tile animation, emissive modulation, and Tiled flip ordering.
    pub fn draw_to_canvas<R: TileImageResolver>(
        &self,
        canvas: &mut Canvas,
        resolver: &mut R,
        options: TileDrawOptions,
    ) {
        let view = options.view;
        let global_opacity = (self.opacity * options.opacity).clamp(0.0, 1.0);
        if global_opacity <= 0.0 {
            return;
        }
        let elapsed = options.elapsed_seconds.unwrap_or(self.time);
        let eye = options
            .camera_center
            .or_else(|| view.map(|v| v.center()))
            .unwrap_or(self.parallax_origin);

        for (layer_index, layer) in self.layers.iter().enumerate() {
            if !layer.visible || layer.opacity <= 0.0 {
                continue;
            }
            if let Some(want_fg) = options.foreground
                && layer.is_foreground != want_fg
            {
                continue;
            }
            let emissive = layer.emissive.clamp(0.0, 1.0);
            if options.emissive_only && emissive <= 0.0 {
                continue;
            }

            let scrolled = (eye - self.parallax_origin) * (Vec2::ONE - layer.parallax);
            let mut moved = layer.world_offset + layer.drift + scrolled;
            if self.snap_parallax && layer.parallax != Vec2::ONE {
                moved = moved.round();
            }

            let tint = layer_color(layer, global_opacity, emissive, &options);
            match layer.kind {
                TileMapLayerKind::Tiles => {
                    draw_tile_layer(self, layer, moved, elapsed, canvas, resolver, view, tint);
                }
                TileMapLayerKind::Objects => {
                    // `obj.position` already includes `layer.world_offset` at load time.
                    let extra_shift = moved - layer.world_offset;
                    for obj in &self.objects {
                        if obj.layer_index != layer_index || !obj.visible {
                            continue;
                        }
                        let Some(base_tile) = &obj.tile else {
                            continue;
                        };
                        let tile = if !base_tile.animation.is_empty() {
                            self.tile_ref_at_time(base_tile.gid, elapsed)
                                .unwrap_or_else(|| base_tile.as_ref_tile())
                        } else {
                            base_tile.as_ref_tile()
                        };
                        if tile.image_path.is_empty() {
                            continue;
                        }
                        let Some(image) = resolver.resolve(tile.image_path) else {
                            continue;
                        };
                        let pos = obj.position + extra_shift;
                        let dest = Rect::from_min_size(pos - obj.size * 0.5, obj.size);
                        let rot = obj.rotation_degrees_ccw.to_radians();
                        let (s, c) = rot.sin_cos();
                        let extent = Vec2::new(
                            c.abs() * obj.size.x + s.abs() * obj.size.y,
                            s.abs() * obj.size.x + c.abs() * obj.size.y,
                        );
                        if view.is_some_and(|v| {
                            !Rect::from_min_size(pos - extent * 0.5, extent).intersects(v)
                        }) {
                            continue;
                        }
                        canvas.surface(resolver.surface_map(tile.image_path), emissive, |canvas| {
                            draw_sprite(canvas, &image, tile.source, dest, tint, rot, obj.flip)
                        });
                    }
                }
                TileMapLayerKind::Image => {
                    let Some(path) = &layer.image_path else {
                        continue;
                    };
                    let Some(image) = resolver.resolve(path) else {
                        continue;
                    };
                    let img_size = image.size();
                    if img_size.x <= 0.0 || img_size.y <= 0.0 {
                        continue;
                    }
                    let pos = self.tiled_to_world(Vec2::new(layer.image_x, layer.image_y)) + moved;
                    let base = Rect::from_min_size(pos - Vec2::new(0.0, img_size.y), img_size);
                    canvas.surface(resolver.surface_map(path), emissive, |canvas| {
                        draw_image_layer(
                            canvas,
                            &image,
                            base,
                            layer.repeat_x,
                            layer.repeat_y,
                            view,
                            tint,
                        )
                    });
                }
            }
        }
    }

    /// Draws only foreground layers (`layer.is_foreground == true`).
    pub fn draw_foreground_to_canvas<R: TileImageResolver>(
        &self,
        canvas: &mut Canvas,
        resolver: &mut R,
        options: TileDrawOptions,
    ) {
        self.draw_to_canvas(canvas, resolver, options.with_foreground(Some(true)));
    }

    /// Draws only emissive layers (`layer.emissive > 0.0`) scaled by `emissive`.
    pub fn draw_emissive_to_canvas<R: TileImageResolver>(
        &self,
        canvas: &mut Canvas,
        resolver: &mut R,
        options: TileDrawOptions,
    ) {
        self.draw_to_canvas(canvas, resolver, options.with_emissive_only(true));
    }
}

fn layer_color(
    layer: &TileMapLayer,
    global_opacity: f32,
    emissive: f32,
    options: &TileDrawOptions,
) -> Color {
    let alpha = (layer.opacity * global_opacity).clamp(0.0, 1.0);
    if options.emissive_only {
        return Color::rgba(
            layer.tint.x,
            layer.tint.y,
            layer.tint.z,
            (alpha * emissive).clamp(0.0, 1.0),
        );
    }
    let lit = options.ambient_tint;
    let r = layer.tint.x * (lit.r + (1.0 - lit.r) * emissive);
    let g = layer.tint.y * (lit.g + (1.0 - lit.g) * emissive);
    let b = layer.tint.z * (lit.b + (1.0 - lit.b) * emissive);
    Color::rgba(r, g, b, alpha)
}

/// The columns and rows (counted from the first of the map, `0..width` and `0..height`) a layer
/// moved by `moved` can show in the world `view`, with two tiles of slack each side, and more where
/// tiles are drawn bigger than that (the draw checks each tile against the view again). The rows count down from the top of the map while the world goes up, so the
/// top of the view is the first row and its bottom the last: both corners are worked out and
/// ordered, which also holds for a map with a `left` and `top` that are not 0 and a view that
/// reaches past the map in every direction. `min > max` means nothing is in view.
pub(crate) fn visible_cells(map: &TileMap, view: Rect, moved: Vec2) -> (i32, i32, i32, i32) {
    // The view in the space of the layer, which `moved` took away from the map.
    let a = map.world_to_tile(view.min() - moved);
    let b = map.world_to_tile(view.max() - moved);
    let first = |p: i32, q: i32, start: i32, more: i32| p.min(q).saturating_sub(start).saturating_sub(more.max(2));
    let last = |p: i32, q: i32, start: i32, more: i32| p.max(q).saturating_sub(start).saturating_add(more.max(2));
    // A tile that stands out to the right is seen from cells that lie to the left of the view.
    let reach = map.reach();
    (
        first(a.0, b.0, map.left, reach.right).max(0),
        last(a.0, b.0, map.left, reach.left).min(map.width - 1),
        first(a.1, b.1, map.top, reach.down).max(0),
        last(a.1, b.1, map.top, reach.up).min(map.height - 1),
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_tile_layer<R: TileImageResolver>(
    map: &TileMap,
    layer: &TileMapLayer,
    moved: Vec2,
    elapsed: f32,
    canvas: &mut Canvas,
    resolver: &mut R,
    view: Option<Rect>,
    tint: Color,
) {
    let (min_col, max_col, min_row, max_row) = match view {
        Some(v) => visible_cells(map, v, moved),
        None => (0, map.width - 1, 0, map.height - 1),
    };

    for row in min_row..=max_row {
        for col in min_col..=max_col {
            let x = col + map.left;
            let y = row + map.top;
            // The tile is borrowed from the map, a cell of a big layer is not worth a copy of
            // its strings, properties and collision every frame.
            let Some(cell) = layer.get_cell_ref(map, x, y) else {
                continue;
            };
            let tile = if cell.tile.is_animated() {
                map.tile_ref_at_time(cell.gid, elapsed).unwrap_or(cell.tile)
            } else {
                cell.tile
            };
            if tile.image_path.is_empty() {
                continue;
            }
            let Some(image) = resolver.resolve(tile.image_path) else {
                continue;
            };
            let corner = Vec2::new(
                col as f32 * map.tile_size.x,
                (map.height - 1 - row) as f32 * map.tile_size.y,
            ) + tile.offset;
            let dest_min = map.origin + moved + corner;
            // A painted tile stands in the corner of its cell after it was turned as well, which changes its sides. It is
            // turned around its middle below.
            let stands = match map.is_painted() && cell.flip.contains(TileFlip::DIAGONAL) {
                true => Vec2::new(tile.size.y, tile.size.x),
                false => tile.size,
            };
            let dest = Rect::from_min_size(dest_min + (stands - tile.size) * 0.5, tile.size);
            if let Some(v) = view
                && !Rect::from_min_size(dest_min, stands).intersects(v)
            {
                continue;
            }
            canvas.surface(
                resolver.surface_map(tile.image_path),
                layer.emissive,
                |canvas| draw_sprite(canvas, &image, tile.source, dest, tint, 0.0, cell.flip),
            );
        }
    }
}

/// Draws a tile sprite honoring Tiled's exact transform order (`tilemap.slang`):
/// diagonal mirror across top-left <-> bottom-right FIRST (`(-y, -x)` in Y-up world space),
/// then horizontal mirror (`-x`), then vertical mirror (`-y`), then CCW rotation.
fn draw_sprite(
    canvas: &mut Canvas,
    image: &Image,
    source: glam::Vec4,
    dest: Rect,
    tint: Color,
    rotation_radians: f32,
    flip: TileFlip,
) {
    let needs_diag = flip.contains(TileFlip::DIAGONAL);
    let has_rot = rotation_radians.abs() > f32::EPSILON;
    if !needs_diag && !has_rot {
        let src = source_rect(source, flip);
        canvas.sprite(image, src, dest, tint);
        return;
    }

    let src = Rect::new(source.x, source.y, source.z - source.x, source.w - source.y);
    let mut mat = Mat2::IDENTITY;
    if needs_diag {
        // Mirror across top-left <-> bottom-right diagonal in Y-up world space: (x, y) -> (-y, -x).
        mat = Mat2::from_cols(Vec2::new(0.0, -1.0), Vec2::new(-1.0, 0.0));
    }
    if flip.contains(TileFlip::HORIZONTAL) {
        mat.x_axis.x = -mat.x_axis.x;
        mat.y_axis.x = -mat.y_axis.x;
    }
    if flip.contains(TileFlip::VERTICAL) {
        mat.x_axis.y = -mat.x_axis.y;
        mat.y_axis.y = -mat.y_axis.y;
    }
    if has_rot {
        mat = Mat2::from_angle(rotation_radians) * mat;
    }

    let center = dest.center();
    let xform = Affine2::from_translation(center)
        * Affine2::from_mat2_translation(mat, Vec2::ZERO)
        * Affine2::from_translation(-center);
    canvas.transformed(xform, |c| {
        c.sprite(image, src, dest, tint);
    });
}

fn source_rect(source: glam::Vec4, flip: TileFlip) -> Rect {
    let (sx, sy, sx2, sy2) = (source.x, source.y, source.z, source.w);
    let w = sx2 - sx;
    let h = sy2 - sy;
    let mut x = sx;
    let mut y = sy;
    let mut rw = w;
    let mut rh = h;
    if flip.contains(TileFlip::HORIZONTAL) {
        x = sx2;
        rw = -w;
    }
    if flip.contains(TileFlip::VERTICAL) {
        y = sy2;
        rh = -h;
    }
    Rect::new(x, y, rw, rh)
}

fn draw_image_layer(
    canvas: &mut Canvas,
    image: &Image,
    base: Rect,
    repeat_x: bool,
    repeat_y: bool,
    view: Option<Rect>,
    tint: Color,
) {
    let size = base.size();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let Some(v) = view else {
        canvas.image(image, base, tint);
        return;
    };
    // One copy more each side of an axis that repeats, panning stays inside what is drawn.
    let ImageRange {
        first_x: x0,
        last_x: x1,
        first_y: y0,
        last_y: y1,
    } = TileMap::compute_image_range(v.min(), v.max(), base.min(), size, repeat_x, repeat_y)
        .padded(repeat_x, repeat_y);
    for iy in y0..=y1 {
        for ix in x0..=x1 {
            let r = Rect::from_min_size(
                base.min() + Vec2::new(ix as f32 * size.x, iy as f32 * size.y),
                size,
            );
            if r.intersects(v) {
                canvas.image(image, r, tint);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn map(name: &str) -> TileMap {
        TileMap::load(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../Horizon.Testing/Assets/examples/checks/tilemap")
                .join(name),
        )
        .expect("the map loads")
    }

    /// A view of `cols` by `rows` tiles whose middle is the middle of the cell (`col`, `row`).
    fn around(map: &TileMap, col: i32, row: i32, cols: f32, rows: f32) -> Rect {
        let size = Vec2::new(cols, rows) * map.tile_size;
        Rect::from_min_size(map.tile_to_world(col, row) - size * 0.5, size)
    }

    #[test]
    fn a_view_of_the_whole_map_sees_every_cell() {
        let map = map("town.tmx");
        let view = Rect::from_min_size(map.min(), map.size());
        assert_eq!(
            visible_cells(&map, view, Vec2::ZERO),
            (0, map.width - 1, 0, map.height - 1)
        );
    }

    #[test]
    fn a_view_over_part_of_the_map_sees_those_cells_and_a_little_more() {
        // The town is 20 by 12 tiles, y up in the world and rows counting down from the top. A
        // view of 4 by 2 tiles centred on the middle of cell (10, 3), near the top, reaches from
        // 8.5 to 12.5 across and from 2.5 to 4.5 down, which is columns 8 to 12 and rows 2 to 4,
        // and the two tiles of slack are on top of that.
        let map = map("town.tmx");
        let (min_col, max_col, min_row, max_row) =
            visible_cells(&map, around(&map, 10, 3, 4., 2.), Vec2::ZERO);
        assert!(
            min_row <= max_row && min_col <= max_col,
            "something is in view"
        );
        assert_eq!((min_col, max_col), (6, 14));
        assert_eq!((min_row, max_row), (0, 6));
        // A view at the bottom is the rows of the bottom, not those of the top.
        let (_, _, low_first, low_last) =
            visible_cells(&map, around(&map, 10, 10, 4., 2.), Vec2::ZERO);
        assert_eq!((low_first, low_last), (7, 11));
    }

    #[test]
    fn a_view_beside_the_map_sees_nothing_and_a_moved_layer_is_seen_where_it_is() {
        let map = map("town.tmx");
        let far = Rect::from_min_size(map.max() + Vec2::splat(500.), Vec2::splat(32.));
        let (c0, c1, r0, r1) = visible_cells(&map, far, Vec2::ZERO);
        assert!(c0 > c1 && r0 > r1);
        let below = Rect::from_min_size(map.min() - Vec2::new(0., 300.), Vec2::new(64., 32.));
        let (_, _, r0, r1) = visible_cells(&map, below, Vec2::ZERO);
        assert!(r0 > r1, "{r0} {r1}");
        // A layer moved 64 (four tiles) to the right shows at the view what is 64 to the left of
        // it.
        let view = around(&map, 12, 3, 2., 2.);
        let still = visible_cells(&map, view, Vec2::ZERO);
        let moved = visible_cells(&map, view, Vec2::new(64., 0.));
        assert_eq!(moved.0, still.0 - 4);
        assert_eq!(moved.1, still.1 - 4);
        assert_eq!((moved.2, moved.3), (still.2, still.3));
    }

    #[test]
    fn a_view_far_out_or_not_a_number_does_not_overflow() {
        let map = map("town.tmx");
        let huge = Rect::from_min_size(Vec2::splat(-3.0e9), Vec2::splat(6.0e9));
        assert_eq!(
            visible_cells(&map, huge, Vec2::ZERO),
            (0, map.width - 1, 0, map.height - 1)
        );
        let nan = Rect::from_min_size(Vec2::NAN, Vec2::splat(16.));
        let _ = visible_cells(&map, nan, Vec2::ZERO);
    }

    /// Its foot is below the view, and to the left of it.
    #[test]
    fn a_tile_that_is_larger_than_its_cell_is_seen_from_far_away() {
        // The map begins with its first tile, which is far above.
        let rows = format!("\"x\", {}", "\".\", ".repeat(38));
        let painted = |size: &str| {
            let text = format!(
                "tiles {{ size: (16, 16), sets: {{ a: {{ image: \"a.png\", size: {size}, kinds: {{ x: {{ tile: (0, 0) }} }} }} }}, \
                 layers: {{ a: {{ rows: [{rows}\"x{}x\"] }} }} }}",
                ".".repeat(38)
            );
            TileMap::read_painted(&text, "maps/a.tiles.hor").unwrap_or_else(|error| panic!("{error}"))
        };
        let foot = 39;
        let sees = |map: &TileMap, row: i32, col: i32| {
            let view = around(map, map.left + col, map.top + row, 1., 1.);
            let (first_col, last_col, first_row, last_row) = visible_cells(map, view, Vec2::ZERO);
            ((first_col..=last_col).contains(&0), (first_row..=last_row).contains(&foot))
        };
        let small = painted("(16, 16)");
        assert_eq!((small.width, small.height), (40, 40));
        assert_eq!(small.reach(), Default::default());
        assert_eq!((sees(&small, foot - 5, 5), sees(&small, foot - 2, 2)), ((false, false), (true, true)));
        // Five cells above its own.
        let tree = painted("(16, 96)");
        assert_eq!(sees(&tree, foot - 5, 5), (true, true));
        assert_eq!(sees(&tree, foot - 7, 7), (false, false));
        let wide = painted("(96, 16)");
        assert_eq!(sees(&wide, foot, 5), (true, true));
        assert_eq!(sees(&wide, foot, 7), (false, true));
    }

    #[test]
    fn drawing_with_a_view_draws_the_visible_tiles_only_and_all_of_them() {
        let map = map("town.tmx");
        let image = Image::from_rgba(
            64,
            64,
            vec![255u8; 64 * 64 * 4],
            horizon_graphics::Filter::Nearest,
        )
        .unwrap();
        let count = |view: Option<Rect>| {
            let mut canvas = Canvas::new();
            let mut resolver = |_: &str| Some(image.clone());
            let mut options = TileDrawOptions::default().with_camera_center(map.parallax_origin);
            options.view = view;
            map.draw_to_canvas(&mut canvas, &mut resolver, options);
            canvas.len()
        };
        let all = count(None);
        // The ground of the town is the bottom two rows of its "solid" layer: a view over the
        // bottom left corner shows tiles, one over the empty sky shows fewer, none off the map.
        let ground = count(Some(around(&map, 2, 11, 3., 1.)));
        let sky = count(Some(around(&map, 2, 1, 3., 1.)));
        assert!(all > ground && ground > 0, "{all} {ground}");
        assert!(ground > sky, "{ground} {sky}");
        assert_eq!(
            count(Some(Rect::from_min_size(
                map.max() + Vec2::splat(400.),
                Vec2::splat(16.)
            ))),
            0
        );
    }
}
