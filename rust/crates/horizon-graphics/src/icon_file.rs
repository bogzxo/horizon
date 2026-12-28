//! Icon files of Windows, which have a drawing for each size.

/// The drawing in a Windows icon file for a width in pixels, the smallest that is at least as wide, else the widest. It is a
/// PNG, unless the file is one of the old kind.
#[must_use]
pub fn icon_frame(ico: &[u8], pixels: u32) -> Option<&[u8]> {
    let [0, 0, 1, 0, low, high] = *ico.first_chunk()? else {
        return None;
    };
    let count = usize::from(u16::from_le_bytes([low, high]));
    let entries = ico.get(6..)?.chunks_exact(16).take(count);
    let (_, start, length) = entries
        .map(|entry| {
            let number = |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
            // One byte has no room for 256, which is written as 0.
            let wide = if entry[0] == 0 { 256 } else { u32::from(entry[0]) };
            (wide, number(12) as usize, number(8) as usize)
        })
        .min_by_key(|(wide, ..)| (*wide < pixels, wide.abs_diff(pixels)))?;
    ico.get(start..start.checked_add(length)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An icon file whose drawings are only their width, as text.
    fn file(widths: &[u32]) -> Vec<u8> {
        let mut file = vec![0, 0, 1, 0, widths.len() as u8, 0];
        let mut drawings = Vec::new();
        for wide in widths {
            let drawing = wide.to_string();
            let start = 6 + 16 * widths.len() + drawings.len();
            file.extend([*wide as u8, *wide as u8, 0, 0, 1, 0, 32, 0]);
            file.extend((drawing.len() as u32).to_le_bytes());
            file.extend((start as u32).to_le_bytes());
            drawings.extend(drawing.into_bytes());
        }
        file.extend(drawings);
        file
    }

    #[test]
    fn the_drawing_of_the_size_that_is_needed_is_taken() {
        let file = file(&[16, 256, 24, 32, 48]);
        for (pixels, taken) in [(16, "16"), (20, "24"), (24, "24"), (36, "48"), (49, "256"), (600, "256"), (0, "16")] {
            assert_eq!(icon_frame(&file, pixels), Some(taken.as_bytes()), "{pixels} px");
        }
    }

    #[test]
    fn what_is_no_icon_file_or_ends_too_early_has_no_drawing() {
        let whole = file(&[16, 32]);
        for bytes in [&b""[..], b"\x89PNG\r\n\x1a\n", &whole[..6], &whole[..20], &whole[..whole.len() - 1]] {
            assert_eq!(icon_frame(bytes, 32), None, "{} bytes", bytes.len());
        }
    }
}
