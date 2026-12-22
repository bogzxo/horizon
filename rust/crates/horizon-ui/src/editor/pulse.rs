use super::{Canvas, CodeEditor, EventCtx, Rect, UnicodeSegmentation, shaped};
use horizon_tween::{UISpring, UISpringPreset};

#[derive(Debug)]
pub(super) struct MatchPulse {
    pub(super) line: usize,
    start: usize,
    end: usize,
    scale: UISpring,
    alpha: UISpring,
}

impl CodeEditor {
    pub fn is_match_pulse_active(&self) -> bool {
        self.match_pulse.is_some() && crate::Appearance::motion_speed() > 0.
    }

    /// Highlight a UTF-8 byte range on one line. A collapsed range highlights
    /// the grapheme at that position, or the final grapheme at end of line.
    pub fn trigger_match_pulse(&mut self, line: usize, start: usize, end: usize) {
        if crate::Appearance::motion_speed() <= 0. || line >= self.doc.line_count() {
            return;
        }
        let text = self.doc.line_at(line);
        if text.is_empty() {
            return;
        }
        let first = start.min(text.len() - 1);
        let last = end.max(first + 1).min(text.len());
        let mut graphemes = text.grapheme_indices(true);
        let Some((start, g)) = graphemes.find(|(i, g)| *i + g.len() > first) else {
            return;
        };
        let end = if start + g.len() >= last {
            start + g.len()
        } else {
            graphemes
                .find_map(|(i, g)| (i + g.len() >= last).then_some(i + g.len()))
                .unwrap_or(text.len())
        };
        let mut scale = UISpring::new(1.28);
        scale.set_target_value(1.);
        let mut alpha = UISpring::new(0.85);
        alpha.set_target_value(0.);
        self.match_pulse = Some(MatchPulse {
            line,
            start,
            end,
            scale,
            alpha,
        });
    }

    pub(super) fn tick_match_pulse(&mut self, ctx: &mut EventCtx, dt: f32) {
        let Some(p) = &mut self.match_pulse else {
            return;
        };
        let speed = crate::Appearance::motion_speed();
        ctx.redraw();
        if speed <= 0. || p.line >= self.doc.line_count() {
            self.match_pulse = None;
            return;
        }
        let growing = p
            .scale
            .step_preset(dt, UISpringPreset::BOUNCY, speed, 0.004);
        let fading = p
            .alpha
            .step_preset(dt, UISpringPreset::SMOOTH, speed, 0.005);
        if !growing && !fading {
            self.match_pulse = None;
        } else {
            ctx.redraw_after(0.);
        }
    }
}

impl MatchPulse {
    pub(super) fn draw(
        &self,
        c: &mut Canvas,
        row: &shaped::Row,
        start: usize,
        end: usize,
        y: f32,
        h: f32,
        theme: &crate::Theme,
    ) {
        let alpha = self.alpha.value().clamp(0., 1.);
        let (start, end) = (self.start.max(start), self.end.min(end));
        if start >= end || alpha <= 0.001 {
            return;
        }
        let grow = (self.scale.value() - 1.).max(0.) * 0.5;
        let ink = theme
            .metrics
            .colors
            .highlight
            .filter(|c| c.a > 0.)
            .unwrap_or_else(|| theme.warning());
        for (x, w) in row.boxes(start, end) {
            let (px, py) = (2. + w * grow, 1. + h * grow);
            let badge = Rect::new(x - px, y - py, w + 2. * px, h + 2. * py);
            let radius = (badge.height * 0.35).min(theme.radius(4.).max(3.));
            c.rounded_rect(badge, radius, ink.with_alpha(alpha * 0.42));
            c.stroke_rect(badge, radius, 1., ink.with_alpha(alpha * 0.88));
        }
    }
}
