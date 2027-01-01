//! A single layout supplies painting, clipping, keyboard focus and hit tests.
use super::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Close,
    Grip,
    Preset(usize),
    Section(usize),
    Row(usize, i32),
    Reset,
    Revert,
    Apply,
}

pub(super) struct Layout {
    pub panel: Rect,
    pub body: Rect,
    pub scroll: f32,
    pub max_scroll: f32,
    row_height: f32,
    n: usize,
    s: f32,
    compact: bool,
}

impl Layout {
    pub fn new(area: Rect, n: usize, offset: Option<Vec2>, scroll: f32, editor: bool) -> Self {
        let s = (area.width / 508.).min(area.height / 424.).clamp(0.001, 1.);
        let gap = (area.width * 0.022).min(area.height * 0.032).min(32.);
        let size = Vec2::new(
            (area.width - 2. * gap).min(if editor { 508. * s } else { 570. * s }),
            (area.height - 2. * gap).min(694. * s),
        );
        let at = offset
            .unwrap_or(Vec2::new(gap, ((area.height - size.y) * 0.5).round()))
            .clamp(Vec2::ZERO, (area.size() - size).max(Vec2::ZERO));
        let panel = Rect::from_min_size(area.min() + at, size);
        let compact = size.y < 570. * s;
        let top = if compact { 151. } else { 192. };
        let bottom = if compact { 109. } else { 150. };
        let body = Rect::new(
            panel.x + 17. * s,
            panel.y + top * s,
            panel.width - 34. * s,
            (panel.height - (top + bottom) * s).max(0.),
        );
        // Divide the page into whole rows. Keep fractional wheel travel
        // in the window so fine trackpads can still advance one row.
        let visible = (body.height / (35. * s)).floor().min(n as f32).max(1.);
        let row_height = (body.height / visible).min(58. * s).max(s);
        let max_scroll = (n as f32 - visible).max(0.) * row_height;
        let scroll = (scroll / row_height).round().clamp(0., (n as f32 - visible).max(0.)) * row_height;
        Self { panel, body, scroll, max_scroll, row_height, n, s, compact }
    }
    fn close(&self) -> Rect {
        Rect::new(self.panel.right() - 58. * self.s, self.panel.y + 12. * self.s, 40. * self.s, 40. * self.s)
    }
    fn tabs(&self, preset: bool, i: usize) -> Rect {
        let s = self.s;
        let n = if preset { PRESETS.len() } else { SECTIONS.len() };
        let width = (self.panel.width - 44. * s) / n as f32;
        let top = if preset { if self.compact { 69. } else { 96. } } else { if self.compact { 107. } else { 145. } };
        Rect::new(
            self.panel.x + 22. * s + i as f32 * width,
            self.panel.y + top * s,
            width,
            if preset { 35. * s } else { 39. * s },
        )
    }
    fn footer(&self, target: Target) -> Rect {
        let width = self.s
            * match target {
                Target::Reset => 135.,
                Target::Apply => 119.,
                _ => 100.,
            };
        let x = match target {
            Target::Reset => self.panel.x + 22. * self.s,
            Target::Apply => self.panel.right() - width - 22. * self.s,
            _ => self.panel.right() - width - 151. * self.s,
        };
        Rect::new(x, self.panel.bottom() - (if self.compact { 50. } else { 62. }) * self.s, width, 39. * self.s)
    }
    pub fn row(&self, i: usize) -> Rect {
        Rect::new(self.body.x, self.body.y + i as f32 * self.row_height - self.scroll, self.body.width, self.row_height)
    }
    fn value(&self, i: usize) -> Rect {
        let r = self.row(i);
        let width = r.width * 0.487;
        let h = (r.height - 6. * self.s).min(34. * self.s);
        Rect::new(r.right() - width - 10. * self.s, r.center().y - 0.5 * h, width, h)
    }
    pub fn hit(&self, p: Vec2) -> Option<Target> {
        if !self.panel.contains(p) {
            return None;
        }
        if self.close().contains(p) {
            return Some(Target::Close);
        }
        if p.y < self.panel.y + 57. * self.s {
            return Some(Target::Grip);
        }
        for i in 0..PRESETS.len() {
            if self.tabs(true, i).contains(p) {
                return Some(Target::Preset(i));
            }
        }
        for i in 0..SECTIONS.len() {
            if self.tabs(false, i).contains(p) {
                return Some(Target::Section(i));
            }
        }
        for target in [Target::Reset, Target::Revert, Target::Apply] {
            if self.footer(target).contains(p) {
                return Some(target);
            }
        }
        if self.body.contains(p) {
            for i in 0..self.n {
                if self.row(i).contains(p) {
                    let v = self.value(i);
                    return Some(Target::Row(i, if v.contains(p) && p.x < v.x + 40. * self.s { -1 } else { 1 }));
                }
            }
        }
        None
    }
}

struct Palette {
    accent: Color,
    ink: Color,
    panel: Color,
    surface: Color,
    hover: Color,
    hair: Color,
    bright: Color,
}
const PLAYER: Palette = Palette {
    accent: Color::rgb8(119, 220, 207),
    ink: Color::rgb8(9, 32, 34),
    panel: Color::rgba8(17, 21, 28, 249),
    surface: Color::rgb8(33, 40, 51),
    hover: Color::rgb8(44, 55, 69),
    hair: Color::rgb8(53, 63, 76),
    bright: Color::rgb8(156, 236, 226),
};
const EDITOR: Palette = Palette {
    accent: Color::rgb8(255, 163, 102),
    ink: Color::rgb8(45, 23, 12),
    panel: Color::rgba8(31, 30, 40, 255),
    surface: Color::rgb8(48, 47, 61),
    hover: Color::rgb8(62, 59, 74),
    hair: Color::rgb8(56, 54, 67),
    bright: Color::rgb8(255, 188, 140),
};

const TEXT: Color = Color::rgb8(242, 245, 251);
const SOFT: Color = Color::rgb8(171, 184, 202);
const DIM: Color = Color::rgb8(131, 146, 166);

const WARNING: Color = Color::rgb8(255, 192, 125);

fn label(c: &mut Canvas, font: &Font, value: &str, area: Rect, size: f32, color: Color, align: f32) {
    if value.is_empty() || area.is_empty() {
        return;
    }
    let extent = font.measure(value, size);
    let size = if extent.x > area.width { size * (area.width / extent.x).max(0.74) } else { size };
    let w = font.measure(value, size).x;
    let at = Vec2::new(
        (area.x + align * (area.width - w)).round(),
        (area.center().y - font.line_height(size) * 0.5).round(),
    );
    if w > area.width + 0.5 {
        c.clipped(area, |c| {
            c.text(font, value, at, size, color);
        });
    } else {
        c.text(font, value, at, size, color);
    }
}

fn arrow(c: &mut Canvas, at: Vec2, sign: f32, s: f32, color: Color) {
    let elbow = at + Vec2::new(sign * 2. * s, 0.);
    let a = at + Vec2::new(-sign * 2. * s, -4. * s);
    let b = at + Vec2::new(-sign * 2. * s, 4. * s);
    c.line(a, elbow, 1.6 * s, color);
    c.line(elbow, b, 1.6 * s, color);
}

impl GraphicsWindow3D {
    fn highlight(&self, target: Target) -> bool {
        let active = if self.keyboard { Some(self.focus) } else { self.hover };
        match (active, target) {
            (Some(Target::Row(i, _)), Target::Row(j, _)) => i == j,
            (active, t) => active == Some(t),
        }
    }
    fn palette(&self) -> &'static Palette {
        if self.editor { &EDITOR } else { &PLAYER }
    }
    fn outline(&self, c: &mut Canvas, l: &Layout, t: Target, r: Rect) {
        if self.keyboard && self.highlight(t) {
            c.stroke_rect(r.expand(2. * l.s), 6. * l.s, 1.6 * l.s, self.palette().accent);
        }
    }
    pub(super) fn paint(
        &self,
        c: &mut Canvas,
        l: &Layout,
        stats: Option<&Stats3D>,
        video: Option<&PresentationReport>,
    ) {
        let p = l.panel;
        let s = l.s;
        let left = p.x + 22. * s;
        let width = p.width - 44. * s;
        let radius = if self.editor { 8. * s } else { 13. * s };
        c.shadow(p.translate(Vec2::new(0., 8. * s)), radius, 26. * s, Color::rgba8(0, 0, 0, 123));
        c.rounded_rect(p, radius, self.palette().panel);
        c.stroke_rect(p, radius, 1. * s, Color::rgba8(171, 202, 222, 55));
        // Native vector sliders stay sharp at non-integer display scale.
        let center = Vec2::new(left + 14. * s, p.y + 34. * s);
        for (i, x) in [-4., 4., -2.].into_iter().enumerate() {
            let y = center.y + (i as f32 - 1.) * 7. * s;
            c.line(Vec2::new(center.x - 11. * s, y), Vec2::new(center.x + 11. * s, y), 1.65 * s, self.palette().accent);
            let dot = Vec2::new(center.x + x * s, y);
            c.circle(dot, 3.85 * s, self.palette().panel);
            c.circle(dot, 2.68 * s, self.palette().accent);
        }
        label(
            c,
            &self.bold,
            if self.editor { "Viewport renderer" } else { "Graphics" },
            Rect::new(left + 36. * s, p.y + 10. * s, width - 193. * s, 46. * s),
            if self.editor { 23. * s } else { 29. * s },
            TEXT,
            0.,
        );
        let close = l.close();
        if self.highlight(Target::Close) {
            c.rounded_rect(close, 6. * s, self.palette().hover);
        }
        for dir in [-1., 1.] {
            let v = Vec2::new(6. * s, 6. * s * dir);
            c.line(close.center() - v, close.center() + v, 1.65 * s, SOFT);
        }
        self.outline(c, l, Target::Close, close);
        let fps = if let Some(fps) = self.timing.fps {
            format!("{:.0} FPS", fps)
        } else if self.editor {
            self.support.backend.clone()
        } else {
            "Live preview".to_owned()
        };
        label(
            c,
            &self.bold,
            &fps,
            Rect::new(close.x - 128. * s, p.y + 11. * s, 110. * s, 43. * s),
            14. * s,
            self.palette().accent,
            1.,
        );
        let adapter = if self.support.adapter.is_empty() {
            "Graphics device pending".to_owned()
        } else if self.editor && self.timing.fps.is_none() {
            self.support.adapter.clone()
        } else {
            format!("{}   /   {}", self.support.adapter, self.support.backend)
        };
        if !l.compact {
            label(c, &self.font, &adapter, Rect::new(left, p.y + 52. * s, width, 24. * s), 14. * s, SOFT, 0.);
        }
        let first = l.tabs(true, 0);
        c.rounded_rect(Rect::new(left, first.y, width, first.height), 6. * s, self.palette().surface);
        for (i, &(quality, name)) in PRESETS.iter().enumerate() {
            let r = l.tabs(true, i);
            let t = Target::Preset(i);
            let selected = self.preview.selected == quality;
            if selected || self.highlight(t) {
                c.rounded_rect(r, 6. * s, if selected { self.palette().accent } else { self.palette().hover });
            }
            label(
                c,
                if selected { &self.bold } else { &self.font },
                name,
                r.expand(-4. * s),
                14. * s,
                if selected { self.palette().ink } else { TEXT },
                0.5,
            );
            if self.preview.presets.contains_key(&quality) {
                c.circle(
                    Vec2::new(r.center().x, r.bottom() - 4. * s),
                    1.6 * s,
                    if selected { self.palette().ink } else { self.palette().accent },
                );
            }
            if selected && self.keyboard && self.highlight(t) {
                c.stroke_rect(r.expand(-2.5 * s), 4. * s, 1.3 * s, self.palette().ink.with_alpha(0.65));
            }
        }
        let line = l.tabs(false, 0).bottom();
        c.fill_rect(Rect::new(left, line, width, s), self.palette().hair);
        for (i, (name, _)) in self.sections().iter().enumerate() {
            let r = l.tabs(false, i);
            let t = Target::Section(i);
            let selected = i == self.section;
            if selected {
                c.fill_rect(Rect::new(r.x, line - 2. * s, r.width, 3. * s), self.palette().accent);
            }
            label(
                c,
                &self.bold,
                name,
                r,
                14.5 * s,
                if selected {
                    self.palette().accent
                } else if self.highlight(t) {
                    TEXT
                } else {
                    SOFT
                },
                0.5,
            );
            self.outline(c, l, t, r.expand(-3. * s));
        }
        self.paint_rows(c, l);
        self.footer(c, l, stats, video);
    }

    fn paint_rows(&self, c: &mut Canvas, l: &Layout) {
        let s = l.s;
        let current = self.preview.current();
        c.clipped(l.body, |c| {
            for (i, row) in self.rows().iter().copied().enumerate() {
                let area = l.row(i);
                if !area.intersects(l.body) {
                    continue;
                }
                let t = Target::Row(i, 0);
                let over = self.highlight(t);
                let disabled = self.disabled(row).is_some();
                let value = l.value(i);
                let mut value_copy = current;
                let modified = self.edit_row(row, &mut value_copy, 0);
                let observed =
                    if modified == "Auto" { self.observed.as_ref().and_then(|v| row.effective(v)) } else { None };
                if i != 0 {
                    c.fill_rect(
                        Rect::new(area.x + 6. * s, area.y, area.width - 12. * s, 1. * s),
                        Color::rgba8(113, 134, 160, 40),
                    );
                }
                if over {
                    c.rounded_rect(area.expand(-2. * s), 7. * s, self.palette().surface);
                }
                let name = Rect::new(area.x + 9. * s, area.y, value.x - area.x - 22. * s, area.height);
                label(c, &self.font, row.name(), name, 16. * s, if disabled { DIM } else { TEXT }, 0.);
                c.rounded_rect(
                    value,
                    5. * s,
                    if disabled {
                        self.palette().surface.with_alpha(0.53)
                    } else if over {
                        self.palette().hover
                    } else {
                        self.palette().surface
                    },
                );
                if disabled {
                    let reason = match row {
                        Row::Scale | Row::Aa if self.support.backend == "Metal" => "Set by MetalFX",
                        Row::Scale | Row::Aa if current.graphics.upscaling.uses_nis() => "Set by NIS",
                        Row::Scale | Row::Aa => "Set by DLSS",
                        Row::Generation if self.support.generation.is_none() => {
                            if self.support.backend == "Metal" {
                                "Choose MetalFX"
                            } else {
                                "Choose DLSS first"
                            }
                        }
                        Row::NisSharpness if self.support.nis.is_none() => "Choose NIS first",
                        Row::Boost if self.support.dynamic_vibrance.is_none() => "Vibrance off",
                        Row::Denoise | Row::Model
                            if self.support.dlss.is_none()
                                && (row != Row::Denoise || self.support.ray_reconstruction.is_none()) =>
                        {
                            "Choose DLSS first"
                        }
                        Row::RayOcclusion
                            if current.graphics.ambient_occlusion == crate::components3d::Switch3D::Off =>
                        {
                            "Occlusion off"
                        }
                        Row::RayReflections if current.graphics.reflections == crate::components3d::Switch3D::Off => {
                            "Reflections off"
                        }
                        _ => "Unavailable",
                    };
                    label(c, &self.font, reason, value, 14. * s, DIM, 0.5);
                } else {
                    let color = if modified == "Auto" { SOFT } else { self.palette().accent };
                    let safe = Rect::new(value.x + 31. * s, value.y, value.width - 62. * s, value.height);
                    label(c, &self.bold, observed.as_deref().unwrap_or(modified), safe, 14.5 * s, color, 0.5);
                    for sign in [-1., 1.] {
                        let at = value.center() + Vec2::new(sign * (0.5 * value.width - 17. * s), 0.);
                        arrow(c, at, sign, s, if over { TEXT } else { SOFT });
                    }
                    self.outline(c, l, t, value);
                }
            }
        });
        if l.max_scroll > 0.5 {
            let frac = l.body.height / (l.body.height + l.max_scroll);
            let y = l.body.y + l.scroll * frac;
            c.rounded_rect(Rect::new(l.body.right() + 4. * s, y, 3. * s, l.body.height * frac), 1.5 * s, DIM);
        }
    }
    fn description(&self) -> (&str, Color) {
        if let Some(why) = self.error.as_deref() {
            return (why, WARNING);
        }
        if let Some((info, bad)) = self.last_event {
            return (info, if bad { WARNING } else { self.palette().accent });
        }
        let t = if self.keyboard { Some(self.focus) } else { self.hover };
        let info = match t {
            Some(Target::Row(i, _)) if i < self.rows().len() => {
                let row = self.rows()[i];
                if let Some(why) = self.disabled(row) {
                    return (why, WARNING);
                }
                if row == Row::Generation && self.support.backend == "Metal" {
                    return (
                        "MetalFX adds one frame between game updates. Both frames keep a sharp HUD. Turns off camera warp.",
                        SOFT,
                    );
                }
                if row == Row::Reconstruction && self.support.backend == "Metal" {
                    use crate::components3d::Upscaling3D::*;
                    let label = match self.preview.current().graphics.upscaling {
                        MetalFxSpatial | MetalFxSpatialPerformance => {
                            "MetalFX scales the scene after Horizon anti-aliasing. The HUD stays sharp."
                        }
                        MetalFxDenoised | MetalFxDenoisedPerformance => {
                            "MetalFX uses surface data and ray distances to reconstruct light and reflections."
                        }
                        _ if self.support.metal_fx_temporal => {
                            "MetalFX uses motion and depth to reconstruct detail. Performance renders half the width and height."
                        }
                        _ if self.support.metal_fx_spatial => {
                            "This device supports spatial scaling. Choose Spatial Quality or Spatial Perf."
                        }
                        _ => "MetalFX is unavailable on this device. Use Native and adjust render scale.",
                    };
                    return (label, SOFT);
                }
                if row == Row::Reconstruction
                    && self.support.nis.is_some()
                    && let Some(why) = self.support.dlss
                {
                    return (why, WARNING);
                }
                if row == Row::Warp {
                    let settings = self.preview.current();
                    if settings.warp == Some(WarpMode::ReflexPrediction) {
                        return (
                            self.support.frame_warp.unwrap_or(
                                "Reflex predicts camera motion. Horizon applies that rotation before display.",
                            ),
                            SOFT,
                        );
                    }
                    if settings.warp == Some(WarpMode::Reflex2) {
                        return (
                            "NVIDIA Frame Warp uses late mouse motion with depth. Needs a separate input thread.",
                            SOFT,
                        );
                    }
                }
                row.help()
            }
            Some(Target::Reset) => "Clear custom settings for this preset only. Apply to keep the change.",
            Some(Target::Apply) => "Keep changes to all presets and continue previewing the scene.",
            Some(Target::Revert) => "Restore every preset to the last applied settings.",
            Some(Target::Close) => "Close without saving pending changes. Escape does the same.",
            Some(Target::Grip) => "Drag this window to inspect a different part of the scene.",
            Some(Target::Preset(i)) => match PRESETS[i].0 {
                Quality3D::Auto => {
                    "Auto follows the game and graphics card. Changes here are saved only for this preset."
                }
                Quality3D::Performance => "Favors faster frames with lighter geometry, shadows and effects.",
                Quality3D::Balanced => "Balances scene detail and frame rate. Each preset remembers its own changes.",
                Quality3D::Quality => "Favors fine surfaces, detailed shadows and dense foliage.",
                Quality3D::Cinematic => "Maximum detail for stills and films. Large scenes may run more slowly.",
            },
            Some(Target::Section(3)) if self.editor => {
                "Choose how Hex renders the scene while you work. These settings stay in the editor."
            }
            _ if self.changed() => "Previewing changes. Apply to keep them or Revert to restore all presets.",
            _ => "Select a preset to customize it. Auto values follow the preset and the scene.",
        };
        (info, SOFT)
    }

    fn live(&self, stats: Option<&Stats3D>, video: Option<&PresentationReport>) -> (String, Color) {
        if let Some(why) = video.and_then(|v| v.unavailable) {
            return (why.to_owned(), WARNING);
        }
        let Some(stats) = stats else { return (String::from("Live preview"), SOFT) };
        let rays = stats.rays;
        if self.section == 2 {
            if let Some(why) = rays.gi_fallback {
                return (why.to_owned(), WARNING);
            }
            if rays.instances > 0 {
                return (
                    format!(
                        "{}   /   {} instances   /   {} MiB geometry   /   {} MiB GI",
                        rays.backend,
                        rays.instances,
                        rays.bytes >> 20,
                        rays.gi_bytes >> 20
                    ),
                    SOFT,
                );
            }
        }
        let r = &stats.reconstruction;
        if let Some(why) = &r.fallback {
            return (why.to_string(), WARNING);
        }
        let [w, h] = r.rendered;
        if w == 0 || h == 0 {
            return ("Waiting for a rendered frame".to_owned(), SOFT);
        }
        use crate::render3d::{DlssQuality, Reconstruction3D};
        let provider = match r.active {
            Reconstruction3D::Native => "Native",
            Reconstruction3D::Nis(_) => "NIS",
            Reconstruction3D::Dlss(_) if r.ray_reconstruction => "DLSS RR",
            Reconstruction3D::Dlss(DlssQuality::Dlaa) => "DLAA",
            Reconstruction3D::Dlss(_) => "DLSS",
            Reconstruction3D::MetalFx(crate::render3d::MetalFxMode::Spatial, _) => "MetalFX Spatial",
            Reconstruction3D::MetalFx(crate::render3d::MetalFxMode::Denoised, _) => "MetalFX Denoise",
            Reconstruction3D::MetalFx(_, _) => "MetalFX",
        };
        let mut info = format!("{provider}   /   {w} x {h}");
        if r.output != r.rendered {
            info += &format!(" to {} x {}", r.output[0], r.output[1]);
        }
        if r.vibrance_active {
            info += "   /   Vibrance";
        }
        if let Some(v) = video {
            if v.latency != Latency::Off {
                info += if v.latency == Latency::Boost { "   /   Reflex Boost" } else { "   /   Reflex" };
            }
            if v.warp_active != WarpMode::Off {
                info += &format!("   /   {:.2}° warp", v.rotation_millidegrees as f32 * 0.001);
            }
            if v.dynamic_configured_hz.is_some() {
                info += "   /   Dynamic";
            }
            if v.interpolated {
                info += "   /   MetalFX 2x";
            } else if let Some(shown) = v.presented {
                info += &format!("   /   {shown} displayed");
            } else if let Some(us) = v.simulation_to_gpu_us.filter(|_| v.latency != Latency::Off) {
                info += &format!("   /   {:.1} ms sim to GPU", us as f64 / 1000.);
            }
        }
        (info, SOFT)
    }
    fn footer(&self, c: &mut Canvas, l: &Layout, stats: Option<&Stats3D>, video: Option<&PresentationReport>) {
        let p = l.panel;
        let s = l.s;
        let left = p.x + 22. * s;
        let width = p.width - 44. * s;
        let (help, color) = self.description();
        c.fill_rect(Rect::new(left, l.body.bottom(), width, s), self.palette().hair);
        let top = l.body.bottom() + 9. * s;
        let size = 13.6 * s;
        for (i, range) in self.font.wrap(help, size, width).into_iter().take(2).enumerate() {
            label(
                c,
                &self.font,
                &help[range],
                Rect::new(left, top + i as f32 * 18. * s, width, 18. * s),
                size,
                color,
                0.,
            );
        }
        if !l.compact {
            let (status, color) = self.live(stats, video);
            let w = if self.changed() { width - 98. * s } else { width };
            let bar = Rect::new(left, p.bottom() - 94. * s, w, 22. * s);
            label(c, &self.font, &status, bar, 13. * s, color, 0.);
            if self.changed() {
                label(
                    c,
                    &self.bold,
                    "Unsaved",
                    Rect::new(bar.right(), bar.y, 98. * s, bar.height),
                    13. * s,
                    self.palette().accent,
                    1.,
                );
            }
        }
        for (t, text) in [(Target::Reset, "Reset preset"), (Target::Revert, "Revert"), (Target::Apply, "Apply")] {
            let r = l.footer(t);
            let hi = self.highlight(t);
            let enabled = match t {
                Target::Reset => self.preview.presets.contains_key(&self.preview.selected),
                _ => self.changed(),
            };
            if t == Target::Apply && enabled {
                c.rounded_rect(r, 6. * s, if hi { self.palette().bright } else { self.palette().accent });
            } else if hi && enabled {
                c.rounded_rect(r, 6. * s, self.palette().hover);
            } else if t != Target::Reset {
                c.rounded_rect(r, 6. * s, self.palette().surface);
            }
            let color = if !enabled {
                DIM
            } else if t == Target::Apply {
                self.palette().ink
            } else {
                TEXT
            };
            label(c, &self.bold, text, r, 15. * s, color, if t == Target::Reset && !hi { 0. } else { 0.5 });
            self.outline(c, l, t, r);
        }
    }
}
