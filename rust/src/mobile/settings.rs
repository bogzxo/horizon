//! The `HORIZON_*` settings of a run on a phone, where a desktop has them in its environment.
//! Mirrors C# `AndroidSettings` (and `IosBootstrap`'s `horizon.env`): lines `NAME=value` in
//! `horizon.env` in the app's files folder, `#` for a comment, only names that start with
//! `HORIZON_` and are made of capital letters, digits and underscores, and a second source (an
//! Android intent's `--es` extras, a simulator's `SIMCTL_CHILD_HORIZON_*`) that wins over the file.
//!
//! Nothing is written to the process environment here: `std::env::set_var` is `unsafe` in
//! edition 2024 and this crate forbids `unsafe`. The launcher crates (`mobile/android`,
//! `mobile/ios`) apply [`ProcessSettings`] once, first thing on the main thread, before any thread
//! of theirs exists. Intent extras need JNI, which android-activity does not expose, so on Android
//! the second source is empty unless the launcher supplies it.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The file in the files folder that is read.
pub const SETTINGS_FILE: &str = "horizon.env";

const PREFIX: &str = "HORIZON_";

/// Whether a name is one of the settings taken.
#[must_use]
pub fn is_setting(name: &str) -> bool {
    name.len() > PREFIX.len()
        && name.starts_with(PREFIX)
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// Settings read from one source and what was wrong with it. A line that cannot be understood is
/// a problem to say, not an error to stop on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessSettings {
    pub values: BTreeMap<String, String>,
    pub problems: Vec<String>,
}

impl ProcessSettings {
    /// Reads the text of a `horizon.env`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (name, value) = match line.split_once('=') {
                Some((name, value)) if is_setting(name.trim()) => (name.trim(), value.trim()),
                _ => {
                    settings.problems.push(format!(
                        "{SETTINGS_FILE} line {} isn't a HORIZON_NAME=value line, it's skipped.",
                        index + 1
                    ));
                    continue;
                }
            };
            settings
                .values
                .insert(name.to_owned(), unquote(value).to_owned());
        }
        settings
    }

    /// Reads `horizon.env` in a folder. A missing file is no settings, not a problem; one that
    /// cannot be read is a problem and no settings.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn read_file(folder: &Path) -> Self {
        let path = folder.join(SETTINGS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => Self {
                values: BTreeMap::new(),
                problems: vec![format!("{} couldn't be read, {e}.", path.display())],
            },
        }
    }

    /// From name and value pairs of another source (an intent's extras, a process environment),
    /// keeping the ones that are settings. Others are skipped without comment: such a source holds
    /// everything.
    #[must_use]
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        Self {
            values: pairs
                .into_iter()
                .filter(|(k, _)| is_setting(k.as_ref()))
                .map(|(k, v)| (k.as_ref().to_owned(), v.as_ref().to_owned()))
                .collect(),
            problems: Vec::new(),
        }
    }

    /// The file's settings with the other source's over them, both sources' problems kept.
    #[must_use]
    pub fn overridden_by(mut self, winner: Self) -> Self {
        self.values.extend(winner.values);
        self.problems.extend(winner.problems);
        self
    }
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

/// A path a run was handed (a screenshot, an input script) made full under a folder: a relative
/// one is taken from the folder, a full one has to be inside it already. `None` when it climbs
/// out, is somewhere else, is the folder itself or is empty or has a NUL, which the caller says in
/// the log rather than writing there. Mirrors C# `AndroidPaths.Inside`, case sensitive. No disk
/// access, `.` and `..` are folded away lexically. On a Unix system a backslash counts as `/`, as C#
/// has it for the paths a person types on a desktop.
#[must_use]
pub fn inside(folder: &Path, path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    if text.trim().is_empty() || text.contains('\0') {
        return None;
    }
    let normalized = if cfg!(windows) {
        path.to_path_buf()
    } else {
        PathBuf::from(text.replace('\\', "/"))
    };
    let root = lexical(folder);
    let full = if normalized.is_absolute() {
        lexical(&normalized)
    } else {
        lexical(&root.join(&normalized))
    };
    (full != root && full.starts_with(&root)).then_some(full)
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_horizon_capitals() {
        assert!(is_setting("HORIZON_SCREENSHOT"));
        assert!(is_setting("HORIZON_LOG_LOOPS2"));
        assert!(!is_setting("HORIZON_"));
        assert!(!is_setting("horizon_screenshot"));
        assert!(!is_setting("PATH"));
        assert!(!is_setting("HORIZON_A-B"));
    }

    #[test]
    fn a_file_is_read_line_by_line() {
        let text = "# comment\n\nHORIZON_SCREENSHOT = shot.png@3\nHORIZON_NAME=\"quoted value\"\nHORIZON_Q='x'\nnot a setting\nPATH=/bin\n=oops\n";
        let settings = ProcessSettings::parse(text);
        assert_eq!(settings.values["HORIZON_SCREENSHOT"], "shot.png@3");
        assert_eq!(settings.values["HORIZON_NAME"], "quoted value");
        assert_eq!(settings.values["HORIZON_Q"], "x");
        assert_eq!(settings.values.len(), 3);
        assert_eq!(settings.problems.len(), 3);
        assert!(settings.problems[0].contains("line 6"));
    }

    #[test]
    fn the_other_source_wins() {
        let file = ProcessSettings::parse("HORIZON_A=1\nHORIZON_B=2\n");
        let extras = ProcessSettings::from_pairs([("HORIZON_B", "3"), ("OTHER", "x")]);
        let merged = file.overridden_by(extras);
        assert_eq!(merged.values["HORIZON_A"], "1");
        assert_eq!(merged.values["HORIZON_B"], "3");
        assert_eq!(merged.values.len(), 2);
    }

    #[test]
    fn a_value_keeps_inner_equals_signs() {
        assert_eq!(
            ProcessSettings::parse("HORIZON_X=a=b\n").values["HORIZON_X"],
            "a=b"
        );
    }

    fn root() -> PathBuf {
        std::env::temp_dir().join("horizon-inside-root")
    }

    #[test]
    fn a_relative_path_is_taken_from_the_folder() {
        let root = root();
        assert_eq!(
            inside(&root, Path::new("shots/a.png")),
            Some(root.join("shots").join("a.png"))
        );
        assert_eq!(
            inside(&root, Path::new("./a/../b.png")),
            Some(root.join("b.png"))
        );
    }

    #[test]
    fn a_path_that_climbs_out_or_is_elsewhere_is_refused() {
        let root = root();
        assert_eq!(inside(&root, Path::new("../x")), None);
        assert_eq!(inside(&root, Path::new("a/../../x")), None);
        assert_eq!(inside(&root, &std::env::temp_dir().join("elsewhere")), None);
        assert_eq!(inside(&root, Path::new("")), None);
        assert_eq!(inside(&root, Path::new(".")), None);
    }

    #[test]
    fn a_full_path_inside_is_kept() {
        let root = root();
        let inner = root.join("a").join("b");
        assert_eq!(inside(&root, &inner), Some(inner));
    }

    #[test]
    fn a_sibling_with_the_same_prefix_is_not_inside() {
        let root = root();
        let sibling = PathBuf::from(format!("{}-other", root.display())).join("x");
        assert_eq!(inside(&root, &sibling), None);
    }
}
