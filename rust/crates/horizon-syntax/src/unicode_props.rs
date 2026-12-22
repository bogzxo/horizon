//! Character properties the TextMate regex engine needs (`\p{L}`, `[[:alpha:]]`, `\w`, scripts) without a
//! Unicode database dependency, so the crate stays dependency free and builds the same on every target.
//!
//! The standard library knows alphabetic, numeric, upper and lower case, whitespace and control characters. The rest
//! (marks, punctuation and symbol categories, the scripts the shipped grammars name) comes from the small range tables
//! below. They are an approximation of Unicode, not the database: general categories outside the tables fall back to
//! "no", and a property name nothing here knows is refused at compile time (`Unsupported`), never silently ignored.

/// A property of one character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prop {
    Any,
    Alpha,
    Alnum,
    Ascii,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    XDigit,
    Word,
    // General categories
    L,
    Lu,
    Ll,
    Lt,
    Lm,
    Lo,
    M,
    Mn,
    Mc,
    Me,
    N,
    Nd,
    Nl,
    No,
    P,
    Pc,
    Pd,
    Ps,
    Pe,
    Pi,
    Pf,
    Po,
    S,
    Sm,
    Sc,
    Sk,
    So,
    Z,
    Zs,
    Zl,
    Zp,
    C,
    Cc,
    Cf,
    Co,
    // Scripts
    Latin,
    Greek,
    Cyrillic,
    Arabic,
    Hebrew,
    Thai,
    Devanagari,
    Han,
    Hiragana,
    Katakana,
    Hangul,
}

impl Prop {
    /// The property a name stands for, case, `_`, `-` and spaces ignored as Oniguruma does.
    pub(crate) fn from_name(name: &str) -> Option<Prop> {
        let key: String = name
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .flat_map(char::to_lowercase)
            .collect();
        Some(match key.as_str() {
            "any" => Prop::Any,
            "alpha" | "alphabetic" => Prop::Alpha,
            "alnum" => Prop::Alnum,
            "ascii" => Prop::Ascii,
            "blank" => Prop::Blank,
            "cntrl" => Prop::Cntrl,
            "digit" => Prop::Digit,
            "graph" => Prop::Graph,
            "lower" | "lowercase" => Prop::Lower,
            "print" => Prop::Print,
            "punct" => Prop::Punct,
            "space" | "whitespace" => Prop::Space,
            "upper" | "uppercase" => Prop::Upper,
            "xdigit" => Prop::XDigit,
            "word" => Prop::Word,
            "l" | "letter" => Prop::L,
            "lu" | "uppercaseletter" => Prop::Lu,
            "ll" | "lowercaseletter" => Prop::Ll,
            "lt" | "titlecaseletter" => Prop::Lt,
            "lm" | "modifierletter" => Prop::Lm,
            "lo" | "otherletter" => Prop::Lo,
            "m" | "mark" | "combiningmark" => Prop::M,
            "mn" | "nonspacingmark" => Prop::Mn,
            "mc" | "spacingmark" => Prop::Mc,
            "me" | "enclosingmark" => Prop::Me,
            "n" | "number" => Prop::N,
            "nd" | "decimalnumber" => Prop::Nd,
            "nl" | "letternumber" => Prop::Nl,
            "no" | "othernumber" => Prop::No,
            "p" | "punctuation" => Prop::P,
            "pc" | "connectorpunctuation" => Prop::Pc,
            "pd" | "dashpunctuation" => Prop::Pd,
            "ps" | "openpunctuation" => Prop::Ps,
            "pe" | "closepunctuation" => Prop::Pe,
            "pi" | "initialpunctuation" => Prop::Pi,
            "pf" | "finalpunctuation" => Prop::Pf,
            "po" | "otherpunctuation" => Prop::Po,
            "s" | "symbol" => Prop::S,
            "sm" | "mathsymbol" => Prop::Sm,
            "sc" | "currencysymbol" => Prop::Sc,
            "sk" | "modifiersymbol" => Prop::Sk,
            "so" | "othersymbol" => Prop::So,
            "z" | "separator" => Prop::Z,
            "zs" | "spaceseparator" => Prop::Zs,
            "zl" | "lineseparator" => Prop::Zl,
            "zp" | "paragraphseparator" => Prop::Zp,
            "c" | "other" => Prop::C,
            "cc" | "control" => Prop::Cc,
            "cf" | "format" => Prop::Cf,
            "co" | "privateuse" => Prop::Co,
            "latin" | "latn" => Prop::Latin,
            "greek" | "grek" => Prop::Greek,
            "cyrillic" | "cyrl" => Prop::Cyrillic,
            "arabic" | "arab" => Prop::Arabic,
            "hebrew" | "hebr" => Prop::Hebrew,
            "thai" => Prop::Thai,
            "devanagari" | "deva" => Prop::Devanagari,
            "han" | "hani" => Prop::Han,
            "hiragana" | "hira" => Prop::Hiragana,
            "katakana" | "kana" => Prop::Katakana,
            "hangul" | "hang" => Prop::Hangul,
            _ => return None,
        })
    }

    pub(crate) fn matches(self, c: char) -> bool {
        let u = c as u32;
        match self {
            Prop::Any => true,
            Prop::Alpha => c.is_alphabetic(),
            Prop::Alnum => c.is_alphanumeric(),
            Prop::Ascii => u < 128,
            Prop::Blank => c == '\t' || is_zs(u),
            Prop::Cntrl => c.is_control(),
            Prop::Digit => is_nd(u),
            Prop::Graph => !c.is_whitespace() && !c.is_control() && !is_unassigned_like(u),
            Prop::Lower => c.is_lowercase(),
            Prop::Print => !c.is_control() && !is_unassigned_like(u),
            Prop::Punct => {
                if u < 128 {
                    c.is_ascii_punctuation()
                } else {
                    is_punct(u)
                }
            }
            Prop::Space => c.is_whitespace(),
            Prop::Upper => c.is_uppercase(),
            Prop::XDigit => c.is_ascii_hexdigit(),
            Prop::Word => is_word(c),
            Prop::L => c.is_alphabetic() && !is_mark(u) && !is_nl(u),
            Prop::Lu => c.is_uppercase(),
            Prop::Ll => c.is_lowercase(),
            Prop::Lt => in_ranges(u, LT),
            Prop::Lm => in_ranges(u, LM),
            Prop::Lo => {
                c.is_alphabetic()
                    && !c.is_uppercase()
                    && !c.is_lowercase()
                    && !in_ranges(u, LT)
                    && !in_ranges(u, LM)
                    && !is_mark(u)
                    && !is_nl(u)
            }
            Prop::M => is_mark(u),
            Prop::Mn => is_mark(u) && !in_ranges(u, MC) && !in_ranges(u, ME),
            Prop::Mc => in_ranges(u, MC),
            Prop::Me => in_ranges(u, ME),
            Prop::N => c.is_numeric() || is_nd(u),
            Prop::Nd => is_nd(u),
            Prop::Nl => is_nl(u),
            Prop::No => c.is_numeric() && !is_nd(u) && !is_nl(u),
            Prop::P => is_p(u),
            Prop::Pc => in_ranges(u, PC),
            Prop::Pd => in_ranges(u, PD),
            Prop::Ps => in_ranges(u, PS),
            Prop::Pe => in_ranges(u, PE),
            Prop::Pi => in_ranges(u, PI),
            Prop::Pf => in_ranges(u, PF),
            Prop::Po => {
                is_p(u)
                    && !in_ranges(u, PC)
                    && !in_ranges(u, PD)
                    && !in_ranges(u, PS)
                    && !in_ranges(u, PE)
                    && !in_ranges(u, PI)
                    && !in_ranges(u, PF)
            }
            Prop::S => is_s(u),
            Prop::Sm => in_ranges(u, SM),
            Prop::Sc => in_ranges(u, SC),
            Prop::Sk => in_ranges(u, SK),
            Prop::So => is_s(u) && !in_ranges(u, SM) && !in_ranges(u, SC) && !in_ranges(u, SK),
            Prop::Z => is_zs(u) || u == 0x2028 || u == 0x2029,
            Prop::Zs => is_zs(u),
            Prop::Zl => u == 0x2028,
            Prop::Zp => u == 0x2029,
            Prop::C => c.is_control() || in_ranges(u, CF) || in_ranges(u, CO),
            Prop::Cc => c.is_control(),
            Prop::Cf => in_ranges(u, CF),
            Prop::Co => in_ranges(u, CO),
            Prop::Latin => in_ranges(u, LATIN),
            Prop::Greek => in_ranges(u, GREEK),
            Prop::Cyrillic => in_ranges(u, CYRILLIC),
            Prop::Arabic => in_ranges(u, ARABIC),
            Prop::Hebrew => in_ranges(u, HEBREW),
            Prop::Thai => in_ranges(u, THAI),
            Prop::Devanagari => in_ranges(u, DEVANAGARI),
            Prop::Han => in_ranges(u, HAN),
            Prop::Hiragana => in_ranges(u, HIRAGANA),
            Prop::Katakana => in_ranges(u, KATAKANA),
            Prop::Hangul => in_ranges(u, HANGUL),
        }
    }
}

/// `\w` of Oniguruma on UTF-8 text: letters, marks, decimal digits and connector punctuation.
pub(crate) fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    c.is_alphanumeric() || is_mark(c as u32) || in_ranges(c as u32, PC)
}

fn in_ranges(u: u32, table: &[(u32, u32)]) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if u < lo {
                std::cmp::Ordering::Greater
            } else if u > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_mark(u: u32) -> bool {
    u >= 0x300 && in_ranges(u, MARKS)
}

fn is_zs(u: u32) -> bool {
    matches!(
        u,
        0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000
    )
}

fn is_nd(u: u32) -> bool {
    if u < 128 {
        return (0x30..=0x39).contains(&u);
    }
    ND_ZEROS.iter().any(|&z| u >= z && u < z + 10) || (0x1D7CE..=0x1D7FF).contains(&u)
}

fn is_nl(u: u32) -> bool {
    in_ranges(u, NL)
}

fn is_p(u: u32) -> bool {
    if u < 128 {
        return matches!(u as u8, b'!'..=b'#' | b'%'..=b'*' | b','..=b'/' | b':' | b';' | b'?' | b'@' | b'['..=b']' | b'_' | b'{' | b'}');
    }
    in_ranges(u, P_NON_ASCII)
}

fn is_punct(u: u32) -> bool {
    is_p(u)
}

fn is_s(u: u32) -> bool {
    if u < 128 {
        return matches!(
            u as u8,
            b'$' | b'+' | b'<' | b'=' | b'>' | b'^' | b'`' | b'|' | b'~'
        );
    }
    in_ranges(u, SM) || in_ranges(u, SC) || in_ranges(u, SK) || in_ranges(u, SO_ONLY)
}

fn is_unassigned_like(u: u32) -> bool {
    // Private use is "assigned" but has no printable glyph, surrogates cannot occur in a char, and the
    // non-characters are never printed.
    in_ranges(u, CO) || (u & 0xFFFE) == 0xFFFE || (0xFDD0..=0xFDEF).contains(&u)
}

// All tables are sorted by their first element, as `in_ranges` needs.

const LT: &[(u32, u32)] = &[
    (0x01C5, 0x01C5),
    (0x01C8, 0x01C8),
    (0x01CB, 0x01CB),
    (0x01F2, 0x01F2),
    (0x1F88, 0x1F8F),
    (0x1F98, 0x1F9F),
    (0x1FA8, 0x1FAF),
    (0x1FBC, 0x1FBC),
    (0x1FCC, 0x1FCC),
    (0x1FFC, 0x1FFC),
];

const LM: &[(u32, u32)] = &[
    (0x02B0, 0x02C1),
    (0x02C6, 0x02D1),
    (0x02E0, 0x02E4),
    (0x02EC, 0x02EC),
    (0x02EE, 0x02EE),
    (0x0374, 0x0374),
    (0x037A, 0x037A),
    (0x0559, 0x0559),
    (0x0640, 0x0640),
    (0x06E5, 0x06E6),
    (0x0E46, 0x0E46),
    (0x10FC, 0x10FC),
    (0x1D2C, 0x1D6A),
    (0x1D78, 0x1D78),
    (0x1D9B, 0x1DBF),
    (0x2071, 0x2071),
    (0x207F, 0x207F),
    (0x2090, 0x209C),
    (0x2C7C, 0x2C7D),
    (0x3005, 0x3005),
    (0x3031, 0x3035),
    (0x303B, 0x303B),
    (0x309D, 0x309E),
    (0x30FC, 0x30FE),
    (0xA015, 0xA015),
    (0xFF70, 0xFF70),
    (0xFF9E, 0xFF9F),
];

const MARKS: &[(u32, u32)] = &[
    (0x0300, 0x036F),
    (0x0483, 0x0489),
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x07A6, 0x07B0),
    (0x0900, 0x0903),
    (0x093A, 0x093C),
    (0x093E, 0x094F),
    (0x0951, 0x0957),
    (0x0962, 0x0963),
    (0x0981, 0x0983),
    (0x09BC, 0x09BC),
    (0x09BE, 0x09CD),
    (0x0A01, 0x0A03),
    (0x0A3C, 0x0A51),
    (0x0A81, 0x0A83),
    (0x0ABC, 0x0ACD),
    (0x0B01, 0x0B03),
    (0x0B3C, 0x0B57),
    (0x0B82, 0x0B82),
    (0x0BBE, 0x0BCD),
    (0x0C00, 0x0C04),
    (0x0C3E, 0x0C56),
    (0x0C81, 0x0C83),
    (0x0CBC, 0x0CD6),
    (0x0D00, 0x0D03),
    (0x0D3B, 0x0D4D),
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECD),
    (0x0F18, 0x0F19),
    (0x0F35, 0x0F35),
    (0x0F37, 0x0F37),
    (0x0F39, 0x0F39),
    (0x0F3E, 0x0F3F),
    (0x0F71, 0x0F84),
    (0x102B, 0x103E),
    (0x1AB0, 0x1AFF),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20FF),
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    (0xFB1E, 0xFB1E),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0x1D165, 0x1D169),
    (0x1D16D, 0x1D172),
    (0xE0100, 0xE01EF),
];

const MC: &[(u32, u32)] = &[
    (0x0903, 0x0903),
    (0x093B, 0x093B),
    (0x093E, 0x0940),
    (0x0949, 0x094C),
    (0x094E, 0x094F),
    (0x0982, 0x0983),
    (0x09BE, 0x09C0),
    (0x09C7, 0x09CC),
    (0x0A03, 0x0A03),
    (0x0A3E, 0x0A40),
    (0x0A83, 0x0A83),
    (0x0ABE, 0x0AC0),
    (0x0B02, 0x0B03),
    (0x0B3E, 0x0B3E),
    (0x0BBE, 0x0BBF),
    (0x0C01, 0x0C03),
    (0x0D02, 0x0D03),
    (0x0D3E, 0x0D40),
    (0x102B, 0x102C),
    (0x1031, 0x1031),
    (0x1038, 0x1038),
    (0x302E, 0x302F),
];

const ME: &[(u32, u32)] = &[
    (0x0488, 0x0489),
    (0x1ABE, 0x1ABE),
    (0x20DD, 0x20E0),
    (0x20E2, 0x20E4),
    (0xA670, 0xA672),
];

const ND_ZEROS: &[u32] = &[
    0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66,
    0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
    0x104A0, 0x11066,
];

const NL: &[(u32, u32)] = &[
    (0x16EE, 0x16F0),
    (0x2160, 0x2182),
    (0x2185, 0x2188),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303A),
    (0xA6E6, 0xA6EF),
];

const PC: &[(u32, u32)] = &[
    (0x005F, 0x005F),
    (0x203F, 0x2040),
    (0x2054, 0x2054),
    (0xFE33, 0xFE34),
    (0xFE4D, 0xFE4F),
    (0xFF3F, 0xFF3F),
];

const PD: &[(u32, u32)] = &[
    (0x002D, 0x002D),
    (0x058A, 0x058A),
    (0x05BE, 0x05BE),
    (0x2010, 0x2015),
    (0x2E3A, 0x2E3B),
    (0x301C, 0x301C),
    (0x3030, 0x3030),
    (0xFE58, 0xFE58),
    (0xFE63, 0xFE63),
    (0xFF0D, 0xFF0D),
];

const PS: &[(u32, u32)] = &[
    (0x0028, 0x0028),
    (0x005B, 0x005B),
    (0x007B, 0x007B),
    (0x201A, 0x201A),
    (0x201E, 0x201E),
    (0x2045, 0x2045),
    (0x207D, 0x207D),
    (0x208D, 0x208D),
    (0x2329, 0x2329),
    (0x3008, 0x3008),
    (0x300A, 0x300A),
    (0x300C, 0x300C),
    (0x300E, 0x300E),
    (0x3010, 0x3010),
    (0x3014, 0x3014),
    (0x3016, 0x3016),
    (0x3018, 0x3018),
    (0x301A, 0x301A),
    (0xFF08, 0xFF08),
    (0xFF3B, 0xFF3B),
    (0xFF5B, 0xFF5B),
    (0xFF5F, 0xFF5F),
    (0xFF62, 0xFF62),
];

const PE: &[(u32, u32)] = &[
    (0x0029, 0x0029),
    (0x005D, 0x005D),
    (0x007D, 0x007D),
    (0x2046, 0x2046),
    (0x207E, 0x207E),
    (0x208E, 0x208E),
    (0x232A, 0x232A),
    (0x3009, 0x3009),
    (0x300B, 0x300B),
    (0x300D, 0x300D),
    (0x300F, 0x300F),
    (0x3011, 0x3011),
    (0x3015, 0x3015),
    (0x3017, 0x3017),
    (0x3019, 0x3019),
    (0x301B, 0x301B),
    (0xFF09, 0xFF09),
    (0xFF3D, 0xFF3D),
    (0xFF5D, 0xFF5D),
    (0xFF60, 0xFF60),
    (0xFF63, 0xFF63),
];

const PI: &[(u32, u32)] = &[
    (0x00AB, 0x00AB),
    (0x2018, 0x2018),
    (0x201B, 0x201C),
    (0x201F, 0x201F),
    (0x2039, 0x2039),
];

const PF: &[(u32, u32)] = &[
    (0x00BB, 0x00BB),
    (0x2019, 0x2019),
    (0x201D, 0x201D),
    (0x203A, 0x203A),
];

const P_NON_ASCII: &[(u32, u32)] = &[
    (0x00A1, 0x00A1),
    (0x00A7, 0x00A7),
    (0x00AB, 0x00AB),
    (0x00B6, 0x00B7),
    (0x00BB, 0x00BB),
    (0x00BF, 0x00BF),
    (0x037E, 0x037E),
    (0x0387, 0x0387),
    (0x055A, 0x055F),
    (0x0589, 0x058A),
    (0x05BE, 0x05BE),
    (0x05C0, 0x05C0),
    (0x05C3, 0x05C3),
    (0x05F3, 0x05F4),
    (0x0609, 0x060A),
    (0x060C, 0x060D),
    (0x061B, 0x061B),
    (0x061D, 0x061F),
    (0x066A, 0x066D),
    (0x06D4, 0x06D4),
    (0x0964, 0x0965),
    (0x0970, 0x0970),
    (0x0E4F, 0x0E4F),
    (0x0E5A, 0x0E5B),
    (0x2010, 0x2027),
    (0x2030, 0x2043),
    (0x2045, 0x2051),
    (0x2053, 0x205E),
    (0x207D, 0x207E),
    (0x208D, 0x208E),
    (0x2308, 0x230B),
    (0x2329, 0x232A),
    (0x2768, 0x2775),
    (0x27C5, 0x27C6),
    (0x27E6, 0x27EF),
    (0x2983, 0x2998),
    (0x29D8, 0x29DB),
    (0x29FC, 0x29FD),
    (0x2CF9, 0x2CFC),
    (0x2CFE, 0x2CFF),
    (0x2E00, 0x2E2E),
    (0x2E30, 0x2E4F),
    (0x3001, 0x3003),
    (0x3008, 0x3011),
    (0x3014, 0x301F),
    (0x3030, 0x3030),
    (0x303D, 0x303D),
    (0x30A0, 0x30A0),
    (0x30FB, 0x30FB),
    (0xFE10, 0xFE19),
    (0xFE30, 0xFE52),
    (0xFE54, 0xFE61),
    (0xFE63, 0xFE63),
    (0xFE68, 0xFE68),
    (0xFE6A, 0xFE6B),
    (0xFF01, 0xFF03),
    (0xFF05, 0xFF0A),
    (0xFF0C, 0xFF0F),
    (0xFF1A, 0xFF1B),
    (0xFF1F, 0xFF20),
    (0xFF3B, 0xFF3D),
    (0xFF3F, 0xFF3F),
    (0xFF5B, 0xFF5B),
    (0xFF5D, 0xFF5D),
    (0xFF5F, 0xFF65),
];

const SM: &[(u32, u32)] = &[
    (0x002B, 0x002B),
    (0x003C, 0x003E),
    (0x007C, 0x007C),
    (0x007E, 0x007E),
    (0x00AC, 0x00AC),
    (0x00B1, 0x00B1),
    (0x00D7, 0x00D7),
    (0x00F7, 0x00F7),
    (0x03F6, 0x03F6),
    (0x0606, 0x0608),
    (0x2044, 0x2044),
    (0x2052, 0x2052),
    (0x207A, 0x207C),
    (0x208A, 0x208C),
    (0x2118, 0x2118),
    (0x2140, 0x2144),
    (0x214B, 0x214B),
    (0x2190, 0x2194),
    (0x219A, 0x219B),
    (0x21A0, 0x21A0),
    (0x21A3, 0x21A3),
    (0x21A6, 0x21A6),
    (0x21AE, 0x21AE),
    (0x21CE, 0x21CF),
    (0x21D2, 0x21D2),
    (0x21D4, 0x21D4),
    (0x21F4, 0x22FF),
    (0x2320, 0x2321),
    (0x237C, 0x237C),
    (0x239B, 0x23B3),
    (0x23DC, 0x23E1),
    (0x25B7, 0x25B7),
    (0x25C1, 0x25C1),
    (0x25F8, 0x25FF),
    (0x266F, 0x266F),
    (0x27C0, 0x27C4),
    (0x27C7, 0x27E5),
    (0x27F0, 0x27FF),
    (0x2900, 0x2982),
    (0x2999, 0x29D7),
    (0x29DC, 0x29FB),
    (0x29FE, 0x2AFF),
    (0x2B30, 0x2B44),
    (0x2B47, 0x2B4C),
    (0xFB29, 0xFB29),
    (0xFE62, 0xFE62),
    (0xFE64, 0xFE66),
    (0xFF0B, 0xFF0B),
    (0xFF1C, 0xFF1E),
    (0xFF5C, 0xFF5C),
    (0xFF5E, 0xFF5E),
    (0xFFE2, 0xFFE2),
    (0xFFE9, 0xFFEC),
    (0x1D6C1, 0x1D6C1),
    (0x1D6DB, 0x1D6DB),
];

const SC: &[(u32, u32)] = &[
    (0x0024, 0x0024),
    (0x00A2, 0x00A5),
    (0x058F, 0x058F),
    (0x060B, 0x060B),
    (0x09F2, 0x09F3),
    (0x0AF1, 0x0AF1),
    (0x0BF9, 0x0BF9),
    (0x0E3F, 0x0E3F),
    (0x17DB, 0x17DB),
    (0x20A0, 0x20C0),
    (0xA838, 0xA838),
    (0xFDFC, 0xFDFC),
    (0xFE69, 0xFE69),
    (0xFF04, 0xFF04),
    (0xFFE0, 0xFFE1),
    (0xFFE5, 0xFFE6),
];

const SK: &[(u32, u32)] = &[
    (0x005E, 0x005E),
    (0x0060, 0x0060),
    (0x00A8, 0x00A8),
    (0x00AF, 0x00AF),
    (0x00B4, 0x00B4),
    (0x00B8, 0x00B8),
    (0x02C2, 0x02C5),
    (0x02D2, 0x02DF),
    (0x02E5, 0x02EB),
    (0x02ED, 0x02ED),
    (0x02EF, 0x02FF),
    (0x0375, 0x0375),
    (0x0384, 0x0385),
    (0x1FBD, 0x1FBD),
    (0x1FBF, 0x1FC1),
    (0x1FCD, 0x1FCF),
    (0x1FDD, 0x1FDF),
    (0x1FED, 0x1FEF),
    (0x1FFD, 0x1FFE),
    (0x309B, 0x309C),
    (0xFF3E, 0xFF3E),
    (0xFF40, 0xFF40),
    (0xFFE3, 0xFFE3),
    (0x1F3FB, 0x1F3FF),
];

// Other symbols that are neither math, currency nor modifier symbols.
const SO_ONLY: &[(u32, u32)] = &[
    (0x00A6, 0x00A6),
    (0x00A9, 0x00A9),
    (0x00AE, 0x00AE),
    (0x00B0, 0x00B0),
    (0x0482, 0x0482),
    (0x2100, 0x2101),
    (0x2103, 0x2106),
    (0x2108, 0x2109),
    (0x2114, 0x2114),
    (0x2116, 0x2117),
    (0x211E, 0x2123),
    (0x2125, 0x2125),
    (0x2127, 0x2127),
    (0x2129, 0x2129),
    (0x212E, 0x212E),
    (0x213A, 0x213B),
    (0x214A, 0x214A),
    (0x214C, 0x214D),
    (0x214F, 0x214F),
    (0x2195, 0x2199),
    (0x219C, 0x219F),
    (0x21A1, 0x21A2),
    (0x21A4, 0x21A5),
    (0x21A7, 0x21AD),
    (0x21AF, 0x21CD),
    (0x21D0, 0x21D1),
    (0x21D3, 0x21D3),
    (0x21D5, 0x21F3),
    (0x2300, 0x2307),
    (0x230C, 0x231F),
    (0x2322, 0x2328),
    (0x232B, 0x237B),
    (0x237D, 0x239A),
    (0x23B4, 0x23DB),
    (0x23E2, 0x2426),
    (0x2440, 0x244A),
    (0x249C, 0x24E9),
    (0x2500, 0x25B6),
    (0x25B8, 0x25C0),
    (0x25C2, 0x25F7),
    (0x2600, 0x266E),
    (0x2670, 0x2767),
    (0x2794, 0x27BF),
    (0x2800, 0x28FF),
    (0x2B00, 0x2B2F),
    (0x2B45, 0x2B46),
    (0x2B4D, 0x2BFF),
    (0x3012, 0x3013),
    (0x3020, 0x3020),
    (0x3036, 0x3037),
    (0x303E, 0x303F),
    (0x3190, 0x3191),
    (0x3196, 0x319F),
    (0x31C0, 0x31E3),
    (0x3200, 0x321E),
    (0x322A, 0x3247),
    (0x3250, 0x3250),
    (0x3260, 0x327F),
    (0x328A, 0x32B0),
    (0x32C0, 0x33FF),
    (0x4DC0, 0x4DFF),
    (0xFFE4, 0xFFE4),
    (0xFFE8, 0xFFE8),
    (0xFFED, 0xFFEE),
    (0xFFFC, 0xFFFD),
    (0x1F000, 0x1F02B),
    (0x1F030, 0x1F093),
    (0x1F0A0, 0x1F0F5),
    (0x1F10D, 0x1F1AD),
    (0x1F1E6, 0x1F202),
    (0x1F210, 0x1F23B),
    (0x1F240, 0x1F248),
    (0x1F250, 0x1F251),
    (0x1F260, 0x1F265),
    (0x1F300, 0x1F3FA),
    (0x1F400, 0x1F6D7),
    (0x1F6DC, 0x1F6EC),
    (0x1F6F0, 0x1F6FC),
    (0x1F700, 0x1F776),
    (0x1F77B, 0x1F7D9),
    (0x1F7E0, 0x1F7EB),
    (0x1F800, 0x1F80B),
    (0x1F810, 0x1F847),
    (0x1F850, 0x1F859),
    (0x1F860, 0x1F887),
    (0x1F890, 0x1F8AD),
    (0x1F900, 0x1FA53),
    (0x1FA60, 0x1FA6D),
    (0x1FA70, 0x1FAFF),
];

const CF: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

const CO: &[(u32, u32)] = &[(0xE000, 0xF8FF), (0xF0000, 0xFFFFD), (0x100000, 0x10FFFD)];

const LATIN: &[(u32, u32)] = &[
    (0x0041, 0x005A),
    (0x0061, 0x007A),
    (0x00AA, 0x00AA),
    (0x00BA, 0x00BA),
    (0x00C0, 0x00D6),
    (0x00D8, 0x00F6),
    (0x00F8, 0x02B8),
    (0x02E0, 0x02E4),
    (0x1D00, 0x1D25),
    (0x1D2C, 0x1D5C),
    (0x1D62, 0x1D65),
    (0x1D6B, 0x1D77),
    (0x1D79, 0x1DBE),
    (0x1E00, 0x1EFF),
    (0x2071, 0x2071),
    (0x207F, 0x207F),
    (0x2090, 0x209C),
    (0x212A, 0x212B),
    (0x2132, 0x2132),
    (0x214E, 0x214E),
    (0x2160, 0x2188),
    (0x2C60, 0x2C7F),
    (0xA722, 0xA787),
    (0xA78B, 0xA7FF),
    (0xAB30, 0xAB5A),
    (0xAB5C, 0xAB64),
    (0xFB00, 0xFB06),
    (0xFF21, 0xFF3A),
    (0xFF41, 0xFF5A),
];

const GREEK: &[(u32, u32)] = &[
    (0x0370, 0x0373),
    (0x0375, 0x0377),
    (0x037A, 0x037D),
    (0x037F, 0x037F),
    (0x0384, 0x0384),
    (0x0386, 0x0386),
    (0x0388, 0x03E1),
    (0x03F0, 0x03FF),
    (0x1D26, 0x1D2A),
    (0x1F00, 0x1FFE),
    (0x2126, 0x2126),
];

const CYRILLIC: &[(u32, u32)] = &[
    (0x0400, 0x0484),
    (0x0487, 0x052F),
    (0x1C80, 0x1C88),
    (0x1D2B, 0x1D2B),
    (0x2DE0, 0x2DFF),
    (0xA640, 0xA69F),
];

const ARABIC: &[(u32, u32)] = &[
    (0x0600, 0x0604),
    (0x0606, 0x060B),
    (0x060D, 0x061A),
    (0x061C, 0x061E),
    (0x0620, 0x063F),
    (0x0641, 0x064A),
    (0x0656, 0x066F),
    (0x0671, 0x06DC),
    (0x06DE, 0x06FF),
    (0x0750, 0x077F),
    (0x08A0, 0x08FF),
    (0xFB50, 0xFDFF),
    (0xFE70, 0xFEFC),
];

const HEBREW: &[(u32, u32)] = &[
    (0x0591, 0x05C7),
    (0x05D0, 0x05EA),
    (0x05EF, 0x05F4),
    (0xFB1D, 0xFB4F),
];

const THAI: &[(u32, u32)] = &[(0x0E01, 0x0E3A), (0x0E40, 0x0E5B)];

const DEVANAGARI: &[(u32, u32)] = &[
    (0x0900, 0x0950),
    (0x0955, 0x0963),
    (0x0966, 0x097F),
    (0xA8E0, 0xA8FF),
];

const HAN: &[(u32, u32)] = &[
    (0x2E80, 0x2E99),
    (0x2E9B, 0x2EF3),
    (0x2F00, 0x2FD5),
    (0x3005, 0x3005),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303B),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFA6D),
    (0xFA70, 0xFAD9),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2EBEF),
    (0x2F800, 0x2FA1D),
    (0x30000, 0x323AF),
];

const HIRAGANA: &[(u32, u32)] = &[
    (0x3041, 0x3096),
    (0x309D, 0x309F),
    (0x1B001, 0x1B11F),
    (0x1F200, 0x1F200),
];

const KATAKANA: &[(u32, u32)] = &[
    (0x30A1, 0x30FA),
    (0x30FD, 0x30FF),
    (0x31F0, 0x31FF),
    (0x32D0, 0x32FE),
    (0x3300, 0x3357),
    (0xFF66, 0xFF6F),
    (0xFF71, 0xFF9D),
    (0x1B000, 0x1B000),
];

const HANGUL: &[(u32, u32)] = &[
    (0x1100, 0x11FF),
    (0x302E, 0x302F),
    (0x3131, 0x318E),
    (0x3200, 0x321E),
    (0x3260, 0x327E),
    (0xA960, 0xA97C),
    (0xAC00, 0xD7A3),
    (0xD7B0, 0xD7C6),
    (0xD7CB, 0xD7FB),
    (0xFFA0, 0xFFBE),
    (0xFFC2, 0xFFC7),
    (0xFFCA, 0xFFCF),
    (0xFFD2, 0xFFD7),
    (0xFFDA, 0xFFDC),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_and_disjoint() {
        for table in [
            LT,
            LM,
            MARKS,
            MC,
            ME,
            NL,
            PC,
            PD,
            PS,
            PE,
            PI,
            PF,
            P_NON_ASCII,
            SM,
            SC,
            SK,
            SO_ONLY,
            CF,
            CO,
            LATIN,
            GREEK,
            CYRILLIC,
            ARABIC,
            HEBREW,
            THAI,
            DEVANAGARI,
            HAN,
            HIRAGANA,
            KATAKANA,
            HANGUL,
        ] {
            for pair in table.windows(2) {
                assert!(pair[0].1 < pair[1].0, "{pair:?}");
            }
            assert!(table.iter().all(|(lo, hi)| lo <= hi));
        }
    }

    #[test]
    fn names_resolve_and_unknown_ones_do_not() {
        assert_eq!(Prop::from_name("Han"), Some(Prop::Han));
        assert_eq!(Prop::from_name("Decimal_Number"), Some(Prop::Nd));
        assert_eq!(Prop::from_name("no such thing"), None);
        assert!(Prop::Sc.matches('$'));
        assert!(Prop::Nd.matches('7'));
        assert!(Prop::Han.matches('\u{4e2d}'));
        assert!(!Prop::Han.matches('a'));
        assert!(is_word('\u{e9}'));
        assert!(!is_word('-'));
    }
}
