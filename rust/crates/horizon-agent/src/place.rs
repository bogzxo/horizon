//! Paths as the tools take and give them: relative to the project, with `/`, and never out of it.

use std::path::{Component, Path, PathBuf};

/// The folders that are open. Paths are relative to the first one, those in another begin with its name.
#[derive(Debug, Clone, Default)]
pub struct Folders(Vec<PathBuf>);

/// Folders that belong to Git and to Hex. What stands there runs or decides, so no tool writes there.
const NOT_WRITTEN: [&str; 2] = [".git", ".hex"];

/// The path of a file that is there, with its links followed.
#[must_use]
pub fn real(path: &Path) -> Option<PathBuf> {
    dunce::canonicalize(path).ok()
}

/// A path without a line behind it, `src/a.rs:12` is `src/a.rs`.
fn without_line(given: &str) -> &str {
    let mut text = given;
    for _ in 0..2 {
        match text.rsplit_once(':') {
            Some((path, line)) if path.len() > 1 && !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit()) => text = path,
            _ => break,
        }
    }
    text
}

impl Folders {
    #[must_use]
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        Self(roots.into_iter().map(|root| real(&root).unwrap_or(root)).collect())
    }

    #[must_use]
    pub fn main(&self) -> &Path {
        self.0.first().map_or(Path::new("."), PathBuf::as_path)
    }

    #[must_use]
    pub fn all(&self) -> &[PathBuf] {
        &self.0
    }

    /// Whether a real path lies in one of the folders.
    #[must_use]
    pub fn contain(&self, path: &Path) -> bool {
        self.0.iter().any(|root| path.starts_with(root))
    }

    /// Where a given path could be meant.
    fn candidates(&self, given: &str) -> Vec<PathBuf> {
        let path = Path::new(given);
        if path.is_absolute() {
            return vec![path.to_path_buf()];
        }
        let mut found: Vec<PathBuf> = self.0.iter().map(|root| root.join(path)).collect();
        // `other/src/a.rs`, where `other` is one of the folders.
        let mut parts = path.components();
        if let Some(Component::Normal(first)) = parts.next() {
            found.extend(self.0.iter().skip(1).filter(|root| root.file_name() == Some(first)).map(|root| root.join(parts.as_path())));
        }
        found
    }

    /// A file or folder that is there. The error says what to do instead.
    pub fn resolve(&self, given: &str) -> Result<PathBuf, String> {
        let given = given.trim();
        if given.is_empty() || given == "." {
            return Ok(self.main().to_path_buf());
        }
        let Some(found) = [given, without_line(given)].into_iter().flat_map(|given| self.candidates(given)).find_map(|path| real(&path)) else {
            return Err(format!("{given} isn't there. find_symbols or search with files finds it."));
        };
        if self.contain(&found) { Ok(found) } else { Err(format!("{given} lies outside of the project.")) }
    }

    /// Where a file may be written, whether it is there or not.
    pub fn resolve_to_write(&self, given: &str) -> Result<PathBuf, String> {
        let given = given.trim();
        if given.is_empty() {
            return Err("Which file? path is empty.".to_owned());
        }
        if Path::new(given).components().any(|part| matches!(part, Component::ParentDir)) {
            return Err(format!("{given} has .. in it. Give the path from the project's folder."));
        }
        let path = match self.resolve(given) {
            Ok(path) => path,
            Err(why) => {
                let wanted = self.candidates(given).into_iter().next().ok_or(why)?;
                // The part of it that is there may be a link to somewhere else.
                let there = wanted.ancestors().skip(1).find(|folder| folder.exists()).unwrap_or(&wanted);
                let rest = wanted.strip_prefix(there).unwrap_or(&wanted);
                real(there).map_or_else(|| wanted.clone(), |there| there.join(rest))
            }
        };
        let Some(root) = self.0.iter().find(|root| path.starts_with(root)) else {
            return Err(format!("{given} lies outside of the project."));
        };
        let inside = path.strip_prefix(root).unwrap_or(&path);
        if let Some(first) = inside.components().next()
            && NOT_WRITTEN.iter().any(|name| first.as_os_str().eq_ignore_ascii_case(name))
        {
            return Err(format!("{given} belongs to Git or Hex itself. No tool writes there."));
        }
        Ok(path)
    }

    /// The path as an answer shows it.
    #[must_use]
    pub fn show(&self, path: &Path) -> String {
        let path = dunce::simplified(path);
        for (at, root) in self.0.iter().enumerate() {
            if let Ok(inside) = path.strip_prefix(root) {
                let inside = inside.to_string_lossy().replace('\\', "/");
                return match root.file_name() {
                    Some(name) if at > 0 => format!("{}/{inside}", name.to_string_lossy()),
                    _ => inside,
                };
            }
        }
        path.to_string_lossy().replace('\\', "/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_path_is_found_from_every_folder_and_never_out_of_them() {
        let here = tempfile::tempdir().expect("a folder");
        let (one, two) = (here.path().join("one"), here.path().join("two"));
        fs::create_dir_all(one.join("src")).expect("a folder");
        fs::create_dir_all(two.join("lib")).expect("a folder");
        for file in [one.join("src/a.rs"), two.join("lib/b.rs"), here.path().join("secret")] {
            fs::write(file, "").expect("written");
        }
        let folders = Folders::new([one, two]);
        let shown = |given: &str| folders.resolve(given).map(|path| folders.show(&path));
        assert_eq!(shown("src/a.rs").as_deref(), Ok("src/a.rs"));
        assert_eq!(shown("src/a.rs:12:3").as_deref(), Ok("src/a.rs"));
        assert_eq!(shown("two/lib/b.rs").as_deref(), Ok("two/lib/b.rs"));
        assert_eq!(shown("lib/b.rs").as_deref(), Ok("two/lib/b.rs"));
        assert!(shown("../secret").is_err_and(|why| why.contains("outside")));
        assert!(shown(&here.path().join("secret").to_string_lossy()).is_err_and(|why| why.contains("outside")));
        assert!(shown("src/b.rs").is_err_and(|why| why.contains("isn't there")));
    }

    #[test]
    fn new_files_stay_in_the_project_and_out_of_git() {
        let here = tempfile::tempdir().expect("a folder");
        let root = here.path().join("one");
        fs::create_dir_all(root.join(".git/hooks")).expect("a folder");
        let folders = Folders::new([root]);
        let new = folders.resolve_to_write("scripts/new/Door.hor").expect("it may be made");
        assert_eq!(folders.show(&new), "scripts/new/Door.hor");
        // Elsewhere than on Windows a drive is a name like every other, and the file lies in the project.
        let drive = cfg!(windows).then_some("C:/Windows/x.txt");
        for refused in ["../out.txt", "scripts/../../out.txt", ".git/hooks/pre-commit", ".GIT/config", ".hex/settings.json", "", "/etc/x"].into_iter().chain(drive) {
            assert!(folders.resolve_to_write(refused).is_err(), "{refused}");
        }
    }
}
