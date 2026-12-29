use glam::Vec2;

/// Logical pixels, with an inclusive top-left and an exclusive bottom-right edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const ZERO: Self = Self::new(0., 0., 0., 0.);
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn from_min_size(min: Vec2, size: Vec2) -> Self {
        Self::new(min.x, min.y, size.x, size.y)
    }
    pub fn from_corners(a: Vec2, b: Vec2) -> Self {
        Self::from_min_size(a.min(b), (b - a).abs())
    }
    pub fn from_center_size(center: Vec2, size: Vec2) -> Self {
        Self::from_min_size(center - size * 0.5, size)
    }
    pub fn min(self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }
    pub fn max(self) -> Vec2 {
        Vec2::new(self.right(), self.bottom())
    }
    pub fn size(self) -> Vec2 {
        Vec2::new(self.width, self.height)
    }
    pub fn center(self) -> Vec2 {
        self.min() + self.size() * 0.5
    }
    pub fn left(self) -> f32 {
        self.x
    }
    pub fn top(self) -> f32 {
        self.y
    }
    pub fn right(self) -> f32 {
        self.x + self.width
    }
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }
    pub fn is_empty(self) -> bool {
        !(self.width > 0. && self.height > 0. && self.min().is_finite() && self.max().is_finite())
    }
    pub fn contains(self, point: Vec2) -> bool {
        point.cmpge(self.min()).all() && point.cmplt(self.max()).all()
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        if self.is_empty() || other.is_empty() {
            return None;
        }
        let min = self.min().max(other.min());
        let size = self.max().min(other.max()) - min;
        (size.min_element() > 0.).then(|| Self::from_min_size(min, size))
    }
    pub fn intersects(self, other: Self) -> bool {
        self.intersection(other).is_some()
    }
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self::from_corners(self.min().min(other.min()), self.max().max(other.max()))
    }
    pub fn inset(self, insets: Insets) -> Self {
        let offset = Vec2::new(insets.left, insets.top);
        Self::from_min_size(
            self.min() + offset,
            (self.size() - insets.size()).max(Vec2::ZERO),
        )
    }
    pub fn area(self) -> f32 {
        if self.is_empty() {
            0.
        } else {
            self.width * self.height
        }
    }
    pub fn is_finite(self) -> bool {
        self.min().is_finite() && self.size().is_finite()
    }
    /// A rect with a negative width or height flipped so it spans the same area.
    pub fn normalized(self) -> Self {
        Self::from_corners(self.min(), self.max())
    }
    /// Whether `other` lies wholly inside this rect.
    pub fn contains_rect(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && other.min().cmpge(self.min()).all()
            && other.max().cmple(self.max()).all()
    }
    /// The point of this rect nearest `point`.
    pub fn clamp_point(self, point: Vec2) -> Vec2 {
        point.clamp(self.min(), self.max().max(self.min()))
    }
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::from_min_size(
            self.min().lerp(other.min(), t),
            self.size().lerp(other.size(), t),
        )
    }
    pub fn translate(self, offset: Vec2) -> Self {
        Self::from_min_size(self.min() + offset, self.size())
    }
    pub fn scale(self, factor: f32) -> Self {
        Self::from_min_size(self.min() * factor, self.size() * factor)
    }
    pub fn expand(self, amount: f32) -> Self {
        self.inset(Insets::all(-amount))
    }
    /// Snap outward so fractional logical coordinates never chop an edge off a scissor.
    pub fn pixel_bounds(self, scale: f32, extent: [u32; 2]) -> Option<[u32; 4]> {
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        let clipped = self.scale(scale).intersection(Self::new(
            0.,
            0.,
            extent[0] as f32,
            extent[1] as f32,
        ))?;
        let min = clipped.min().floor().as_uvec2();
        let max = clipped.max().ceil().as_uvec2().min(extent.into());
        (max.x > min.x && max.y > min.y).then(|| [min.x, min.y, max.x - min.x, max.y - min.y])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Insets {
    pub const ZERO: Self = Self::all(0.);
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    pub const fn all(value: f32) -> Self {
        Self::symmetric(value, value)
    }
    pub const fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self::new(horizontal, vertical, horizontal, vertical)
    }
    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }
    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }
    pub fn size(self) -> Vec2 {
        Vec2::new(self.horizontal(), self.vertical())
    }
    pub fn scale(self, factor: f32) -> Self {
        Self::new(
            self.left * factor,
            self.top * factor,
            self.right * factor,
            self.bottom * factor,
        )
    }
}
impl std::ops::Add for Insets {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(
            self.left + rhs.left,
            self.top + rhs.top,
            self.right + rhs.right,
            self.bottom + rhs.bottom,
        )
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Origin {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}
impl Origin {
    pub fn factor(self) -> Vec2 {
        use Origin::*;
        let x = match self {
            TopLeft | Left | BottomLeft => 0.,
            Top | Center | Bottom => 0.5,
            _ => 1.,
        };
        let y = match self {
            TopLeft | Top | TopRight => 0.,
            Left | Center | Right => 0.5,
            _ => 1.,
        };
        Vec2::new(x, y)
    }
    /// The origin whose factor is nearest `factor`, each axis snapped to 0, 0.5 or 1.
    pub fn from_factor(factor: Vec2) -> Self {
        let snap = |v: f32| {
            if v < 0.25 {
                0
            } else if v < 0.75 {
                1
            } else {
                2
            }
        };
        match (snap(factor.x), snap(factor.y)) {
            (0, 0) => Self::TopLeft,
            (1, 0) => Self::Top,
            (2, 0) => Self::TopRight,
            (0, 1) => Self::Left,
            (1, 1) => Self::Center,
            (2, 1) => Self::Right,
            (0, _) => Self::BottomLeft,
            (1, _) => Self::Bottom,
            _ => Self::BottomRight,
        }
    }
    pub fn point(self, rect: Rect) -> Vec2 {
        rect.min() + rect.size() * self.factor()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_and_hits_agree() {
        let a = Rect::new(-2., 1.5, 12., 4.);
        let b = Rect::new(10., 1., 2., 5.);
        assert!(!a.intersects(b));
        let edge = Vec2::new(10., 2.);
        assert!(b.contains(edge) && !a.contains(edge));
        assert_eq!(a.pixel_bounds(1.5, [12, 13]), Some([0, 2, 12, 7]));
        assert!(a.inset(Insets::all(20.)).is_empty());
        assert_eq!(a.pixel_bounds(f32::NAN, [1, 1]), None);
        assert_eq!(Origin::Center.point(a), a.center());
    }
}

/// One step along an outline. An outline begins with a move, and each further move begins another contour of it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum OutlineStep {
    Move(Vec2),
    Line(Vec2),
    Quad { control: Vec2, to: Vec2 },
    Cubic { from_control: Vec2, to_control: Vec2, to: Vec2 },
    /// Back to where the contour began.
    Close,
}
