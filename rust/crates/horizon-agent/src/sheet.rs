//! Frames of a film side by side on one image, each with its number, for models that take images and no video.

/// Pixels between two frames.
const GAP: usize = 4;
/// Pixels of the image for one of a digit.
const DOT: usize = 2;
const DIGIT: [usize; 2] = [5, 7];

/// The digits as rows of dots, the highest bit is the left one of five.
const DIGITS: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
    [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

/// An image that gets filled from the left to the right and from the top to the bottom.
#[derive(Debug)]
pub struct Sheet {
    cell: [usize; 2],
    columns: usize,
    size: [usize; 2],
    pixels: Vec<u8>,
    filled: usize,
}

/// A part of an image, from its left upper corner on, with its width and height.
pub type Part = [u32; 4];

impl Sheet {
    /// Room for `frames` of the size `cell`, at most `width` pixels wide.
    #[must_use]
    pub fn new(cell: [u32; 2], frames: usize, width: u32) -> Self {
        let cell = cell.map(|side| side.max(1) as usize);
        let fits = ((width as usize + GAP) / (cell[0] + GAP)).max(1);
        // As few empty places as there can be, 12 frames as 4 by 3 and not as 5 by 3.
        let frames = frames.max(1);
        let columns = (1..=fits.min(frames)).rev().find(|columns| frames.is_multiple_of(*columns) && frames / columns <= columns + 1).unwrap_or(fits.min(frames));
        let rows = frames.div_ceil(columns);
        let size = [columns * (cell[0] + GAP) - GAP, rows * (cell[1] + GAP) - GAP];
        let mut pixels = vec![24; size[0] * size[1] * 4];
        pixels.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
        Self { cell, columns, size, pixels, filled: 0 }
    }

    /// Puts a part of an image of RGBA pixels to the next place, with a number in its corner.
    pub fn add(&mut self, image: &[u8], size: [u32; 2], part: Part, number: u64) {
        let at = [self.filled % self.columns * (self.cell[0] + GAP), self.filled / self.columns * (self.cell[1] + GAP)];
        self.filled += 1;
        let [width, height] = size.map(|side| side as usize);
        let [left, top, wide, high] = part.map(|side| side as usize);
        if image.len() < width * height * 4 || at[1] + self.cell[1] > self.size[1] {
            return;
        }
        let wide = wide.min(self.cell[0]).min(width.saturating_sub(left));
        for row in 0..high.min(self.cell[1]).min(height.saturating_sub(top)) {
            let from = ((top + row) * width + left) * 4;
            let to = ((at[1] + row) * self.size[0] + at[0]) * 4;
            self.pixels[to..to + wide * 4].copy_from_slice(&image[from..from + wide * 4]);
        }
        self.write(&number.to_string(), at);
    }

    /// White digits on black, which can be read on every frame.
    fn write(&mut self, digits: &str, at: [usize; 2]) {
        let step = (DIGIT[0] + 1) * DOT;
        let room = [(digits.len() * step + 3 * DOT).min(self.cell[0]), ((DIGIT[1] + 4) * DOT).min(self.cell[1])];
        for y in 0..room[1] {
            for x in 0..room[0] {
                let dot = [(x / DOT).checked_sub(2), (y / DOT).checked_sub(2)];
                let is_lit = if let [Some(x), Some(y)] = dot {
                    let digit = digits.as_bytes().get(x / (DIGIT[0] + 1)).map(|digit| usize::from(digit.wrapping_sub(b'0')));
                    let rows = digit.and_then(|digit| DIGITS.get(digit));
                    let bit = x % (DIGIT[0] + 1);
                    bit < DIGIT[0] && rows.and_then(|rows| rows.get(y)).is_some_and(|row| row >> (DIGIT[0] - 1 - bit) & 1 == 1)
                } else {
                    false
                };
                let at = ((at[1] + y) * self.size[0] + at[0] + x) * 4;
                self.pixels[at..at + 3].fill(if is_lit { 255 } else { 0 });
            }
        }
    }

    /// Its width and height, and its RGBA pixels.
    #[must_use]
    pub fn finish(self) -> ([u32; 2], Vec<u8>) {
        (self.size.map(|side| side as u32), self.pixels)
    }

    #[must_use]
    pub const fn columns(&self) -> usize {
        self.columns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_stand_in_rows_that_fit() {
        let columns = |frames, cell| Sheet::new(cell, frames, 1568).columns();
        assert_eq!([12, 6, 4, 1, 3].map(|frames| columns(frames, [384, 216])), [4, 3, 4, 1, 3]);
        assert_eq!(columns(12, [900, 500]), 1, "wide ones stand below each other");
        assert_eq!(columns(7, [384, 216]), 4, "one place stays empty");
        assert_eq!(Sheet::new([384, 216], 12, 1568).finish().0, [1548, 656]);
    }

    #[test]
    fn a_part_of_a_frame_comes_to_its_place_with_its_number() {
        // 60 by 40 pixels, red as their column and green as their row.
        let image: Vec<u8> = (0..40_u8).flat_map(|y| (0..60_u8).flat_map(move |x| [x, y, 7, 255])).collect();
        let mut sheet = Sheet::new([50, 30], 2, 200);
        sheet.add(&image, [60, 40], [10, 5, 50, 30], 1);
        sheet.add(&image, [60, 40], [10, 5, 50, 30], 28);
        let ([width, height], pixels) = sheet.finish();
        assert_eq!([width, height], [104, 30]);
        let pixel = |x: usize, y: usize| &pixels[(y * 104 + x) * 4..][..4];
        assert_eq!(pixel(49, 29), [59, 34, 7, 255], "the last of the first frame");
        assert_eq!(pixel(52, 25), [24, 24, 24, 255], "between them");
        assert_eq!(pixel(54 + 49, 0), [59, 5, 7, 255]);
        // The middle bar of the 1 is lit, and what is beside it isn't.
        assert_eq!((pixel(4 + 4, 4 + 6)[0], pixel(4, 4 + 6)[0]), (255, 0));
        // Too small an image changes nothing.
        let mut sheet = Sheet::new([50, 30], 1, 200);
        sheet.add(&[0; 16], [60, 40], [0, 0, 50, 30], 3);
        assert!(sheet.finish().1.iter().all(|byte| [24, 255].contains(byte)));
    }
}
