use std::sync::OnceLock;

/// A font of KaTeX, the ones the layout has its measures from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Face {
    Ams,
    Calligraphic,
    Fraktur,
    FrakturBold,
    Main,
    MainBold,
    MainBoldItalic,
    MainItalic,
    MathBoldItalic,
    MathItalic,
    Sans,
    SansBold,
    SansItalic,
    Script,
    /// Brackets and signs in four sizes, this is the smallest.
    Size1,
    Size2,
    Size3,
    Size4,
    Typewriter,
}

struct File {
    face: Face,
    /// As the layout calls it.
    name: &'static str,
    bytes: &'static [u8],
}

macro_rules! files {
    ($($face:ident $name:literal,)*) => {
        &[$(File {
            face: Face::$face,
            name: $name,
            bytes: include_bytes!(concat!("../../../../Horizon/Assets/fonts/katex/KaTeX_", $name, ".ttf")),
        },)*]
    };
}

/// In the order of [`Face`].
static FILES: &[File] = files![
    Ams "AMS-Regular",
    Calligraphic "Caligraphic-Regular",
    Fraktur "Fraktur-Regular",
    FrakturBold "Fraktur-Bold",
    Main "Main-Regular",
    MainBold "Main-Bold",
    MainBoldItalic "Main-BoldItalic",
    MainItalic "Main-Italic",
    MathBoldItalic "Math-BoldItalic",
    MathItalic "Math-Italic",
    Sans "SansSerif-Regular",
    SansBold "SansSerif-Bold",
    SansItalic "SansSerif-Italic",
    Script "Script-Regular",
    Size1 "Size1-Regular",
    Size2 "Size2-Regular",
    Size3 "Size3-Regular",
    Size4 "Size4-Regular",
    Typewriter "Typewriter-Regular",
];

impl Face {
    pub fn all() -> impl ExactSizeIterator<Item = Face> {
        FILES.iter().map(|file| file.face)
    }
    /// The TrueType file.
    pub fn bytes(self) -> &'static [u8] {
        FILES[self as usize].bytes
    }
    /// Whether the font has a glyph for `letter`.
    pub fn has(self, letter: char) -> bool {
        static PARSED: OnceLock<Vec<ttf_parser::Face<'static>>> = OnceLock::new();
        let parsed = PARSED.get_or_init(|| {
            let parse = |file: &File| ttf_parser::Face::parse(file.bytes, 0).expect("a font that comes with the crate");
            FILES.iter().map(parse).collect()
        });
        parsed[self as usize].glyph_index(letter).is_some_and(|glyph| glyph.0 != 0)
    }
    /// The font that the layout calls `name`, or another one of these if only that has `letter`.
    pub(crate) fn with(name: &str, letter: char) -> Option<Self> {
        let named = FILES.iter().find(|file| file.name == name).map(|file| file.face);
        let others = [Face::Main, Face::Size1, Face::Size2, Face::Ams, Face::MathItalic];
        named.into_iter().chain(others).find(|face| face.has(letter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_are_in_the_order_of_the_faces() {
        assert!(Face::all().enumerate().all(|(at, face)| at == face as usize));
        assert_eq!(FILES.len(), Face::Typewriter as usize + 1);
    }

    #[test]
    fn a_letter_comes_from_its_own_font_first() {
        assert_eq!(Face::with("Math-Italic", 'x'), Some(Face::MathItalic));
        assert_eq!(Face::with("Main-Regular", '∑'), Some(Face::Size1));
        assert_eq!(Face::with("CJK-Regular", '字'), None);
        assert_eq!(Face::with("Main-Regular", 'д'), None);
    }
}
