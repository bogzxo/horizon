//! Path rules shared by every content source.
//!
//! Package (indexed) paths use forward slashes, are case sensitive on every host and may
//! not leave their root — the normalization of `IndexedContent` in C#. Disk paths are
//! handled lexically (no filesystem access needed to normalize `.`/`..`), so the same
//! code works on `wasm32-unknown-unknown`.
//!
//! Both `/` and `\` are treated as separators everywhere; Windows drive prefixes
//! (`C:`) and UNC prefixes are recognized host-independently.

use crate::error::{ContentError, Result};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Whether `path` is rooted: starts with a separator, a drive (`C:`) or a UNC share.
pub fn is_rooted(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.first() == Some(&b'/') || bytes.first() == Some(&b'\\') {
        return true;
    }
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Whether `path` is already in the canonical form packages keep: forward slashes,
/// relative, no empty segments and no `.`/`..`. The empty path (the package root) is
/// canonical.
pub fn is_canonical(path: &str) -> bool {
    if path.contains('\\') || is_rooted(path) {
        return false;
    }
    // A trailing slash leaves an empty final part, caught by the segment check.
    !path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
        || path.is_empty()
}

/// Normalizes a relative package path: both slashes accepted, empty segments and `.`
/// collapse, `..` pops the previous segment. Leaving the root is an error.
pub fn normalize_relative(path: &str) -> Result<String> {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if out.pop().is_none() {
                    return Err(ContentError::invalid_path(
                        path,
                        "A package path cannot leave its root.",
                    ));
                }
            }
            part => out.push(part),
        }
    }
    Ok(out.join("/"))
}

/// Alias with the name the C# documentation uses.
pub fn normalize_package_path(path: &str) -> Result<String> {
    normalize_relative(path)
}

/// Normalizes a rooted path lexically to forward-slash form, collapsing `.`/`..`
/// without ever going above the root. A drive prefix is kept (`C:/a/b`), a UNC prefix
/// keeps server and share (`//server/share/...`).
pub fn normalize_absolute(path: &str) -> String {
    let (prefix, rest) = split_root_prefix(path);
    let mut out: Vec<&str> = Vec::new();
    for part in rest.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                // The server (and the share) of a UNC path are not segments to pop;
                // the first two components are the prefix itself, kept aside already.
                let _ = out.pop();
            }
            part => out.push(part),
        }
    }
    let mut result = prefix.replace('\\', "/");
    if !result.is_empty() && !result.ends_with('/') {
        result.push('/');
    }
    result.push_str(&out.join("/"));
    result
}

/// Splits a leading drive or UNC prefix off a path. Returns the prefix in forward-slash
/// form (with no trailing separator beyond the UNC's leading `//`) and the remainder.
fn split_root_prefix(path: &str) -> (&str, &str) {
    let bytes = path.as_bytes();
    // Drive: "C:" possibly followed by a separator.
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = &path[..2];
        let rest = &path[2..];
        // Return the drive without a trailing slash; the caller re-adds one.
        return (drive, rest);
    }
    // UNC: two leading separators, then server/share stay in the prefix.
    if path.starts_with("//")
        || path.starts_with("\\\\")
        || path.starts_with("/\\")
        || path.starts_with("\\/")
    {
        let mut parts = path[2..].splitn(3, ['/', '\\']);
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let consumed = 2 + server.len() + 1 + share.len();
        // The prefix borrows the caller's string when it is already slash-clean enough;
        // callers only compare and re-emit it, so rebuilding is unnecessary here: return
        // a slice up to the share (may contain backslashes; normalize_absolute consumers
        // compare through strip_prefix_path which also normalizes).
        (
            path[..consumed.min(path.len())].trim_end_matches(['/', '\\']),
            &path[consumed.min(path.len())..],
        )
    } else if bytes.first() == Some(&b'/') || bytes.first() == Some(&b'\\') {
        ("/", &path[1..])
    } else {
        ("", path)
    }
}

/// Strips `prefix` from an absolute path (both normalized first), returning the rest as
/// a relative forward-slash path — `Some("")` when they are equal. Comparison is
/// case-insensitive on Windows, like `Path.GetRelativePath` there.
pub fn strip_prefix_path(path: &str, prefix: &str) -> Option<String> {
    let path = normalize_absolute(path);
    let prefix = normalize_absolute(prefix);
    let eq = |a: &str, b: &str| -> bool {
        #[cfg(windows)]
        {
            a.eq_ignore_ascii_case(b)
        }
        #[cfg(not(windows))]
        {
            a == b
        }
    };
    if eq(&path, &prefix) {
        return Some(String::new());
    }
    let mut rest = path.strip_prefix(&prefix)?;
    if let Some(stripped) = rest.strip_prefix('/') {
        rest = stripped;
    } else if cfg!(windows) {
        // Case-insensitive prefix match with different casing.
        let bare = prefix.trim_end_matches('/');
        if path.len() <= bare.len() || !eq(&path[..bare.len()], bare) {
            return None;
        }
        rest = path[bare.len()..].trim_start_matches('/');
    } else {
        return None;
    }
    Some(rest.to_string())
}

/// The parent of a forward-slash content path (`"a/b"` -> `"a"`, `"a"` -> `""`).
pub fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[..index],
        None => "",
    }
}

/// The final segment of a path written with either slash.
pub fn file_name(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

/// Joins two content paths with a forward slash. An empty folder yields `file` alone.
pub fn join_content(folder: &str, file: &str) -> String {
    if folder.is_empty() {
        return file.to_string();
    }
    let folder = folder.trim_end_matches(['/', '\\']);
    let file = file.trim_start_matches(['/', '\\']);
    if folder.is_empty() {
        file.to_string()
    } else {
        format!("{folder}/{file}")
    }
}

/// The file name without its last extension (`"a.b.hor"` -> `"a.b"`), like
/// `Path.GetFileNameWithoutExtension`.
pub fn file_stem(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(0) | None => name.to_string(),
        Some(index) => name[..index].to_string(),
    }
}

/// Lexically normalizes a host path (no filesystem access, so it works on
/// `wasm32-unknown-unknown`): `.` and empty parts vanish, `..` pops the previous part and
/// can never climb above a root. A relative path keeps the `..` it cannot resolve.
pub fn normalize_os_path(path: &Path) -> PathBuf {
    let mut prefix: Option<&OsStr> = None;
    let mut rooted = false;
    let mut parts: Vec<&OsStr> = Vec::new();
    let mut climbs = 0usize;
    for component in path.components() {
        match component {
            Component::Prefix(p) => prefix = Some(p.as_os_str()),
            Component::RootDir => rooted = true,
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() && !rooted {
                    climbs += 1;
                }
            }
            Component::Normal(part) => parts.push(part),
        }
    }
    let mut out = PathBuf::new();
    if let Some(prefix) = prefix {
        out.push(prefix);
    }
    if rooted {
        out.push(std::path::MAIN_SEPARATOR_STR);
    }
    for _ in 0..climbs {
        out.push("..");
    }
    out.extend(parts);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Makes `path` absolute against `base` and normalizes it lexically, like
/// `Path.GetFullPath(path, base)`. Both slash kinds are separators. Relative paths resolve
/// against `base`; rooted paths stand alone. An empty `path` is `base` itself.
pub fn lexical_absolute(base: &Path, path: &str) -> PathBuf {
    if path.is_empty() {
        return normalize_os_path(base);
    }
    let host = to_host_separators(path);
    let host = Path::new(&host);
    if host.is_absolute() {
        normalize_os_path(host)
    } else {
        normalize_os_path(&base.join(host))
    }
}

/// The process working directory, or `.` where there is none (the browser).
pub fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The parts of a host path that count when comparing two of them: the prefix and the names.
fn comparable_parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// The relative path from `from` to `to` (both absolute), `..` parts included, like
/// `Path.GetRelativePath`. Returns `"."` when they are equal. Names compare ignoring case on
/// Windows only.
pub fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_parts = comparable_parts(from);
    let to_parts = comparable_parts(to);
    let same = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let common = from_parts
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut out = PathBuf::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    out.extend(&to_parts[common..]);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Converts a path string to the host separator form (`\` on Windows, `/` elsewhere),
/// the way a C# path is made host-native before it is used.
pub fn to_host_separators(path: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    path.chars()
        .map(|c| if c == '/' || c == '\\' { sep } else { c })
        .collect()
}

/// A host path as a forward-slash string.
pub fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A forward-slash content path as a host path.
pub fn to_os_path(path: &str) -> PathBuf {
    PathBuf::from(to_host_separators(path))
}

/// Normalizes a relative package path, `None` where it is invalid (asking whether a path
/// exists is no error).
pub fn try_normalize(path: &str) -> Option<String> {
    normalize_relative(path).ok()
}

/// Whether `path` is directly inside `dir` (one level), both canonical forward-slash paths.
pub fn is_within_dir(path: &str, dir: &str) -> bool {
    if dir.is_empty() {
        return !path.is_empty() && !path.contains('/');
    }
    path.strip_prefix(dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

/// Whether `path` is anywhere below `dir`, both canonical forward-slash paths.
pub fn is_under_dir(path: &str, dir: &str) -> bool {
    if dir.is_empty() {
        return !path.is_empty();
    }
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// The parent directory of a path written with either slash, like `Path.GetDirectoryName`:
/// `Some("a")` for `a/b`, `Some("")` for `b`, `Some("/")` for `/b`, and `None` for the
/// empty path or a bare root.
pub fn parent_dir(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind(['/', '\\']) {
        Some(0) => Some(&path[..1]),
        Some(index) => Some(trimmed[..index].trim_end_matches(['/', '\\'])),
        None => Some(""),
    }
}

/// Matches a file name against a Win32-style enumeration pattern (`*` any run, `?` one
/// character), case sensitively — the rule packages use on every host. As in the Win32
/// expressions `Directory.EnumerateFiles` translates, `*.*` means everything.
pub fn matches_pattern(pattern: &str, name: &str) -> bool {
    let pattern = if pattern == "*.*" { "*" } else { pattern };
    wildcard_match(
        pattern.chars().collect::<Vec<_>>().as_slice(),
        name.chars().collect::<Vec<_>>().as_slice(),
    )
}

/// Like [`matches_pattern`] but ignoring case (so `*.HOR` finds `moves.hor`).
pub fn matches_pattern_ignore_case(pattern: &str, name: &str) -> bool {
    matches_pattern(&pattern.to_lowercase(), &name.to_lowercase())
}

/// The match rule of a host directory listing: case-insensitive on Windows, exact elsewhere.
pub fn matches_pattern_host(pattern: &str, name: &str) -> bool {
    if cfg!(windows) {
        matches_pattern_ignore_case(pattern, name)
    } else {
        matches_pattern(pattern, name)
    }
}

/// Classic `*`/`?` wildcard match with one level of backtracking.
fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (usize::MAX, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star_p = p;
            star_t = t;
            p += 1;
        } else if star_p != usize::MAX {
            p = star_p + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooted_detection() {
        assert!(is_rooted("/abs/path"));
        assert!(is_rooted("\\abs\\path"));
        assert!(is_rooted("C:\\abs"));
        assert!(is_rooted("C:/abs"));
        assert!(is_rooted("//server/share"));
        assert!(!is_rooted("Assets/data"));
        assert!(!is_rooted(""));
        assert!(is_rooted("a:b")); // drive-relative still counts as rooted here
    }

    #[test]
    fn canonical_detection() {
        assert!(is_canonical(""));
        assert!(is_canonical("Assets/data/moves.hor"));
        assert!(!is_canonical("Assets\\data"));
        assert!(!is_canonical("./Assets"));
        assert!(!is_canonical("Assets//data"));
        assert!(!is_canonical("Assets/data/"));
        assert!(!is_canonical("/Assets"));
        assert!(!is_canonical("Assets/../data"));
    }

    #[test]
    fn relative_normalization() {
        assert_eq!(
            normalize_relative("Assets\\data\\moves.hor").unwrap(),
            "Assets/data/moves.hor"
        );
        assert_eq!(
            normalize_relative("./Assets//data/./deep/../moves.hor").unwrap(),
            "Assets/data/moves.hor"
        );
        assert_eq!(normalize_relative("").unwrap(), "");
        assert_eq!(
            normalize_relative("Assets/maps/../data/moves.hor").unwrap(),
            "Assets/data/moves.hor"
        );
        assert!(normalize_relative("../outside.hor").is_err());
        assert!(normalize_relative("Assets/../../outside.hor").is_err());
    }

    #[test]
    fn pattern_matching() {
        assert!(matches_pattern("*", "anything"));
        assert!(matches_pattern("*.*", "readme"));
        assert!(matches_pattern("*.*", "a.hor"));
        assert!(matches_pattern("*.hor", "moves.hor"));
        assert!(!matches_pattern("*.hor", "moves.txt"));
        assert!(matches_pattern("moves.*", "moves.hor"));
        assert!(matches_pattern("m?ves.hor", "moves.hor"));
        assert!(!matches_pattern("*.hor", "moves.HOR")); // case sensitive, like a package
        assert!(matches_pattern("*", ""));
        assert!(matches_pattern("*.hor", ".hor")); // ".hor" does match "*.hor"
    }

    #[test]
    fn absolute_normalization_and_stripping() {
        assert_eq!(normalize_absolute("/a/b/../c"), "/a/c");
        assert_eq!(normalize_absolute("C:\\a\\.\\b"), "C:/a/b");
        assert_eq!(
            strip_prefix_path("/root/Assets/a.hor", "/root").unwrap(),
            "Assets/a.hor"
        );
        assert_eq!(strip_prefix_path("/root", "/root").unwrap(), "");
        assert!(strip_prefix_path("/other/a.hor", "/root").is_none());
        assert!(strip_prefix_path("/roo/a.hor", "/root").is_none());
    }

    #[test]
    fn lexical_absolute_joins_and_clamps() {
        let base = Path::new("/root");
        let show = |path: PathBuf| path.to_string_lossy().replace('\\', "/");
        assert_eq!(show(lexical_absolute(base, "a/b")), "/root/a/b");
        assert_eq!(show(lexical_absolute(base, "")), "/root");
        assert_eq!(show(lexical_absolute(base, "../outside")), "/outside");
        assert_eq!(show(lexical_absolute(base, "/abs")), "/abs");
    }
}
