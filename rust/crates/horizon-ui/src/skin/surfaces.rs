//! The vertical colour ramps a skin gives to the surfaces of its components (`surface_styles`, C# `UISurfaceStyles`):
//! a role such as `button` or `panel` and under it a state, each with a top and a bottom colour, a split ramp when it
//! says an `upper` and a `lower`, an edge, an inner edge and a corner radius. A component that asks for a role the
//! skin has no style for paints itself with the colours of the theme.

use std::collections::BTreeMap;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_hidl::Value;

use super::{SkinLoadError, parse_color};

/// How many rows C# cuts a ramp in.
pub const SURFACE_ROWS: usize = 128;

/// The most roles a skin can give a style, the same as C#.
pub const MAX_SURFACE_ROLES: usize = 128;

/// The states of a surface a style can be given. The component says which one applies, a state a role says
/// nothing for is painted as its `normal` one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SurfaceState {
    Normal,
    Hover,
    Pressed,
    Default,
    Disabled,
    Selected,
    SelectedUnfocused,
    Inactive,
}

impl SurfaceState {
    const COUNT: usize = 8;

    /// The state by the name a skin gives it (`selected_unfocused`, `Hover`), as C# reads an enum from a script.
    pub fn from_name(name: &str) -> Option<Self> {
        let flat: String = name
            .chars()
            .filter(|c| *c != '_' && *c != '-')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        Some(match flat.as_str() {
            "normal" => Self::Normal,
            "hover" => Self::Hover,
            "pressed" => Self::Pressed,
            "default" => Self::Default,
            "disabled" => Self::Disabled,
            "selected" => Self::Selected,
            "selectedunfocused" => Self::SelectedUnfocused,
            "inactive" => Self::Inactive,
            _ => return None,
        })
    }
}

/// What one state of one role is painted with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfacePaint {
    pub top: Color,
    pub bottom: Color,
    /// The colours either side of the middle of a split ramp, `None` for a plain one.
    pub split: Option<(Color, Color)>,
    pub border: Color,
    pub inner: Color,
    pub radius: f32,
}

impl SurfacePaint {
    /// The colour a row of the ramp has, `rows` being how many the ramp is cut in (C# cuts it in 128).
    pub fn sample(&self, row: usize, rows: usize) -> Color {
        let half = rows / 2;
        if let Some((upper, lower)) = self.split {
            return if row < half {
                self.top.lerp(upper, row as f32 / (half.max(2) - 1) as f32)
            } else {
                lower.lerp(self.bottom, (row - half) as f32 / (half.max(2) - 1) as f32)
            };
        }
        self.top
            .lerp(self.bottom, row as f32 / (rows.max(2) - 1) as f32)
    }

    /// The colour the ramp has a fraction `v` of the way down the surface (0 top, 1 bottom): the 128 rows read linearly at
    /// their centres, the first and last half row held, as the GPU reads the column C# makes of it.
    pub fn ramp_at(&self, v: f32) -> Color {
        let at =
            (v.clamp(0.0, 1.0) * SURFACE_ROWS as f32 - 0.5).clamp(0.0, (SURFACE_ROWS - 1) as f32);
        let row = at.floor() as usize;
        let next = (row + 1).min(SURFACE_ROWS - 1);
        self.sample(row, SURFACE_ROWS)
            .lerp(self.sample(next, SURFACE_ROWS), at - row as f32)
    }

    /// The colour of the middle, which is what a surface too small for a ramp is filled with.
    pub fn fallback(&self) -> Color {
        self.top.lerp(self.bottom, 0.5)
    }
}

/// The styles of a skin, by role and state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceStyles {
    roles: BTreeMap<String, [Option<SurfacePaint>; SurfaceState::COUNT]>,
}

impl SurfaceStyles {
    pub fn is_empty(&self) -> bool {
        self.roles.is_empty()
    }

    pub fn roles(&self) -> impl Iterator<Item = &str> {
        self.roles.keys().map(String::as_str)
    }

    /// The style of `role` in `state`, its normal one when it says nothing for the state.
    pub fn get(&self, role: &str, state: SurfaceState) -> Option<SurfacePaint> {
        let paints = self.roles.get(role)?;
        paints[state as usize].or(paints[SurfaceState::Normal as usize])
    }

    pub fn has(&self, role: &str, state: SurfaceState) -> bool {
        self.get(role, state).is_some()
    }

    /// Reads the `surface_styles` of a skin, with the complaints C# has.
    pub fn read(value: &Value) -> Result<Self, SkinLoadError> {
        let Some(roles) = value.as_object().filter(|r| r.len() <= MAX_SURFACE_ROLES) else {
            return Err(SkinLoadError::new(format!(
                "surface_styles has to be an object with up to {MAX_SURFACE_ROLES} roles."
            )));
        };
        let mut styles = Self::default();
        for (role, states) in roles {
            styles
                .roles
                .insert(role.clone(), Self::read_role(role, states)?);
        }
        Ok(styles)
    }

    fn read_role(
        role: &str,
        states: &Value,
    ) -> Result<[Option<SurfacePaint>; SurfaceState::COUNT], SkinLoadError> {
        let Some(states) = states.as_object() else {
            return Err(SkinLoadError::new(format!(
                "surface_styles.{role} has to be an object of states."
            )));
        };
        let mut paints = [None; SurfaceState::COUNT];
        for (key, entry) in states {
            let at = format!("surface_styles.{role}.{key}");
            let state = SurfaceState::from_name(key).ok_or_else(|| {
                SkinLoadError::new(format!(
                    "{at}: '{key}' isn't a state of a surface, normal, hover, pressed, default, disabled, selected, selected_unfocused or inactive."
                ))
            })?;
            let Some(properties) = entry.as_object() else {
                return Err(SkinLoadError::new(format!(
                    "{at} has to give one object for this state."
                )));
            };
            if paints[state as usize].is_some() {
                return Err(SkinLoadError::new(format!(
                    "{at} has to give one object for this state."
                )));
            }
            paints[state as usize] = Some(Self::read_paint(&at, properties)?);
        }
        Ok(paints)
    }

    fn read_paint(at: &str, properties: &[(String, Value)]) -> Result<SurfacePaint, SkinLoadError> {
        let color = |key: &str| -> Result<Option<Color>, SkinLoadError> {
            properties
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| {
                    parse_color(value).map(Color::clamped).ok_or_else(|| {
                        SkinLoadError::new(format!("{at}.{key} has to be a colour."))
                    })
                })
                .transpose()
        };
        let top =
            color("top")?.ok_or_else(|| SkinLoadError::new(format!("{at} needs a top colour.")))?;
        let bottom = color("bottom")?.unwrap_or(top);
        let (upper, lower) = (color("upper")?, color("lower")?);
        let split = match (upper, lower) {
            (Some(upper), Some(lower)) => Some((upper, lower)),
            (None, None) => None,
            _ => {
                return Err(SkinLoadError::new(format!(
                    "{at} needs both upper and lower colours for a split ramp."
                )));
            }
        };
        let radius = match properties.iter().find(|(name, _)| name == "radius") {
            Some((_, value)) => value
                .as_f64()
                .ok_or_else(|| SkinLoadError::new(format!("{at}.radius has to be a number.")))?
                .max(0.0) as f32,
            None => 0.0,
        };
        Ok(SurfacePaint {
            top,
            bottom,
            split,
            border: color("border")?.unwrap_or(Color::TRANSPARENT),
            inner: color("inner")?.unwrap_or(Color::TRANSPARENT),
            radius,
        })
    }

    /// `over` laid on this, a role at a time: a role it says replaces the one it has.
    pub fn merged_with(mut self, over: SurfaceStyles) -> Self {
        self.roles.extend(over.roles);
        self
    }

    /// Paints `role` in `state` into `rect`, `tint` multiplied into every colour and `radius` instead of the
    /// style's own when given. Says whether the skin has a style for it, and nothing is drawn when it has none.
    pub fn draw(
        &self,
        canvas: &mut impl Draw2D,
        role: &str,
        state: SurfaceState,
        rect: Rect,
        tint: Color,
        radius: Option<f32>,
    ) -> bool {
        self.draw_across(canvas, role, state, rect, tint, radius, false)
    }

    /// [`draw`](Self::draw) with the ramp running along the surface from left to right instead of from top to
    /// bottom when `across` is set (C# `UIDrawList.Surface(..., across: true)`, a vertical scroll bar's track and
    /// thumb are cut so), the top colour at the left edge and the bottom one at the right.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_across(
        &self,
        canvas: &mut impl Draw2D,
        role: &str,
        state: SurfaceState,
        rect: Rect,
        tint: Color,
        radius: Option<f32>,
        across: bool,
    ) -> bool {
        let Some(paint) = self.get(role, state) else {
            return false;
        };
        let radius = radius.unwrap_or(paint.radius);
        let mul = |c: Color| Color::rgba(c.r * tint.r, c.g * tint.g, c.b * tint.b, c.a * tint.a);
        // A surface with nothing to paint in is left alone, as C# leaves an empty rect, the edges too
        if rect.is_empty() {
            return true;
        }
        match paint.split {
            None if paint.top == paint.bottom => canvas.rounded_rect(rect, radius, mul(paint.top)),
            None => canvas.gradient(rect, radius, mul(paint.top), mul(paint.bottom), across),
            Some(_) => {
                // Linear interpolation between C# ramp texel centres, including the one-texel
                // transition at the split. Clip the full ramp once for a continuous corner.
                let length = if across { rect.width } else { rect.height };
                canvas.rounded_clip(rect, radius, |canvas| {
                    let texel = length / SURFACE_ROWS as f32;
                    let marks = [
                        0.0,
                        0.5 * texel,
                        (SURFACE_ROWS / 2) as f32 * texel - 0.5 * texel,
                        (SURFACE_ROWS / 2) as f32 * texel + 0.5 * texel,
                        length - 0.5 * texel,
                        length,
                    ];
                    for pair in marks.windows(2) {
                        let (from, to) = (pair[0], pair[1]);
                        if to - from <= 0.0 {
                            continue;
                        }
                        let band = if across {
                            Rect::from_min_size(
                                rect.min() + Vec2::new(from, 0.0),
                                Vec2::new(to - from, rect.height),
                            )
                        } else {
                            Rect::from_min_size(
                                rect.min() + Vec2::new(0.0, from),
                                Vec2::new(rect.width, to - from),
                            )
                        };
                        let (start, end) = (
                            mul(paint.ramp_at(from / length)),
                            mul(paint.ramp_at(to / length)),
                        );
                        if start == end {
                            canvas.fill_rect(band, start);
                        } else {
                            canvas.gradient(band, 0.0, start, end, across);
                        }
                    }
                });
            }
        }
        if paint.border.a > 0.0 {
            canvas.stroke_rect(rect, radius, 1.0, mul(paint.border));
        }
        if paint.inner.a > 0.0 {
            canvas.stroke_rect(
                rect.expand(-1.0),
                (radius - 1.0).max(0.0),
                1.0,
                mul(paint.inner),
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_graphics::{Canvas, DrawList, draw_list::Replay};

    #[test]
    fn split_ramp_records_one_rounded_scope_for_all_five_bands() {
        let pack = crate::skin::SkinPack::from_hidl(
            r#"let skin = { surface_styles: {
            panel: { normal: { top: vec(1,0,0,1), upper: vec(0,1,0,1),
                lower: vec(0,0,1,1), bottom: vec(1,1,1,1) } }
        } };"#,
        )
        .unwrap();
        let styles = &pack.metrics.surface_styles;
        let rect = Rect::new(0., 0., 96., 64.);
        let mut list = DrawList::new();
        assert!(styles.draw(
            &mut list,
            "panel",
            SurfaceState::Normal,
            rect,
            Color::WHITE,
            Some(28.)
        ));
        let mut direct = Canvas::new();
        styles.draw(
            &mut direct,
            "panel",
            SurfaceState::Normal,
            rect,
            Color::WHITE,
            Some(28.),
        );
        let mut replayed = Canvas::new();
        list.replay(&mut replayed, &Replay::default());
        assert_eq!(direct.batch_count(), replayed.batch_count());
        assert!(direct.batch_count() >= 2);
        let mut square = DrawList::new();
        styles.draw(
            &mut square,
            "panel",
            SurfaceState::Normal,
            rect,
            Color::WHITE,
            Some(0.),
        );
        assert_ne!(list.fingerprint(), square.fingerprint());
    }
}
