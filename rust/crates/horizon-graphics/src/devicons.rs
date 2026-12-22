//! Devicon language and tool logos (the font C# Hex's file tree uses), looked up by name.
//!
//! `Font::devicons()` is the font; [`devicon_char`] gives the glyph of a logo by its local alias
//! (`rust`, `csharp`, `python`, ...), the code points of `Horizon/Assets/fonts/devicon/devicons.hor`
//! (Devicon v2.16.0, plain non-wordmark glyphs).

/// Alias and code point of every logo, sorted by alias.
pub const DEVICONS: &[(&str, u32)] = &[
    ("angular", 59667),
    ("bash", 59718),
    ("c", 59800),
    ("clojure", 59764),
    ("cmake", 59770),
    ("cpp", 59802),
    ("csharp", 59808),
    ("css", 59809),
    ("dart", 59818),
    ("docker", 59843),
    ("elixir", 59867),
    ("erlang", 59878),
    ("fsharp", 59918),
    ("git", 59949),
    ("go", 59965),
    ("gradle", 59966),
    ("haskell", 59992),
    ("html", 60007),
    ("java", 60031),
    ("javascript", 60033),
    ("kotlin", 60085),
    ("kubernetes", 60093),
    ("lua", 60115),
    ("markdown", 60123),
    ("maven", 60130),
    ("mongodb", 60149),
    ("mysql", 60157),
    ("nginx", 60181),
    ("nodejs", 60196),
    ("perl", 60255),
    ("php", 60264),
    ("postgresql", 60281),
    ("powershell", 60285),
    ("python", 60316),
    ("r", 60379),
    ("react", 60348),
    ("redis", 60360),
    ("ruby", 60387),
    ("rust", 60390),
    ("sass", 60398),
    ("scala", 60399),
    ("sqlite", 60446),
    ("svelte", 60464),
    ("swift", 60468),
    ("typescript", 60515),
    ("visualstudio", 60551),
    ("vscode", 60558),
    ("vue", 60566),
    ("webpack", 60578),
    ("wordpress", 60588),
    ("yaml", 60597),
];

/// The glyph of the logo called `name` in the Devicon font, `None` for a name that is no logo.
#[must_use]
pub fn devicon_char(name: &str) -> Option<char> {
    DEVICONS
        .binary_search_by(|(entry, _)| (*entry).cmp(name))
        .ok()
        .and_then(|i| char::from_u32(DEVICONS[i].1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted_and_resolve() {
        assert!(DEVICONS.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(devicon_char("rust"), char::from_u32(60390));
        assert_eq!(devicon_char("nope"), None);
    }
}
