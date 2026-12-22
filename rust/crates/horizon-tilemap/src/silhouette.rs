/// CPU silhouette mask for a tile image (alpha >= threshold means filled).
#[derive(Clone, Debug)]
pub struct SilhouetteMask {
    pub width: u32,
    pub height: u32,
    filled: Vec<bool>,
}

impl SilhouetteMask {
    pub fn from_rgba(width: u32, height: u32, pixels: &[u8], alpha_threshold: u8) -> Self {
        let mut filled = vec![false; (width as usize) * (height as usize)];
        for i in 0..filled.len() {
            let a = pixels.get(i * 4 + 3).copied().unwrap_or(0);
            filled[i] = a >= alpha_threshold;
        }
        Self {
            width,
            height,
            filled,
        }
    }

    pub fn filled(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        self.filled[(y * self.width + x) as usize]
    }

    /// Sample using float pixel coords (clamped), matching C# behavior.
    pub fn filled_f(&self, x: f32, y: f32) -> bool {
        if self.width == 0 || self.height == 0 {
            return true;
        }
        let col = (x.floor() as i32).clamp(0, self.width as i32 - 1) as u32;
        let row = (y.floor() as i32).clamp(0, self.height as i32 - 1) as u32;
        self.filled(col, row)
    }
}
