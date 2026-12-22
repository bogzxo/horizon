//! Paths written in a model, and the files behind them.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::ImportFiles;

/// The largest file a model may name, 4 GiB. glTF can't address more in one buffer either.
const MAX_FILE: u64 = 1 << 32;

/// Files of one folder on the disk. A link that leads out of the folder is refused like a path that does.
pub struct FolderFiles {
    limit: PathBuf,
    /// The model's folder inside `limit`.
    folder: String,
}

impl FolderFiles {
    /// `folder` is where the model lies.
    pub fn new(folder: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self { limit: folder.as_ref().canonicalize()?, folder: String::new() })
    }

    /// For a model that may use files of its whole project, such as `../textures/wall.png`. `model` is the
    /// model's own path inside the project.
    pub fn in_project(project: impl AsRef<Path>, model: &str) -> io::Result<Self> {
        let refuse = |message: String| io::Error::new(io::ErrorKind::PermissionDenied, message);
        let model = inside("", model).map_err(refuse)?;
        let folder = model.rsplit_once('/').map_or("", |(folder, _)| folder).into();
        Ok(Self { limit: project.as_ref().canonicalize()?, folder })
    }

    /// The file that [`read`](ImportFiles::read) would read for this path. It exists and lies in the folder.
    pub fn resolve(&self, path: &str) -> io::Result<PathBuf> {
        let refuse = |message: String| io::Error::new(io::ErrorKind::PermissionDenied, message);
        let path = inside("", path).map_err(refuse)?;
        let file = self.limit.join(&path).canonicalize()?;
        if !file.starts_with(&self.limit) {
            return Err(refuse(format!("{path} leads out of the folder")));
        }
        Ok(file)
    }
}

impl ImportFiles for FolderFiles {
    fn folder(&self) -> &str {
        &self.folder
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let refuse = |message: String| io::Error::new(io::ErrorKind::PermissionDenied, message);
        let file = std::fs::File::open(self.resolve(path)?)?;
        let about = file.metadata()?;
        if !about.is_file() || about.len() > MAX_FILE {
            return Err(refuse(format!("{path} is not a file of at most 4 GiB")));
        }
        let mut bytes = Vec::with_capacity(about.len() as usize);
        // The limit holds as well when the file grows in the meantime.
        file.take(MAX_FILE).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// Names Windows keeps for devices, in every folder and with any extension.
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

fn is_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end();
    let numbered = |prefix: &str| {
        let number = stem.get(..3).filter(|s| s.eq_ignore_ascii_case(prefix)).and(stem.get(3..));
        number.is_some_and(|n| {
            matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}")
        })
    };
    DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d)) || numbered("COM") || numbered("LPT")
}

/// The same path without `.` and `..` and with `/` only, or why it isn't allowed. It never leaves the
/// folder on any system, whichever system the importer runs on.
///
/// `folder` is where the path starts, and is clean already. `..` may lead out of it, but not further up.
pub fn inside(folder: &str, path: &str) -> Result<String, String> {
    let path = path.replace('\\', "/");
    if path.starts_with('/') || path.contains(':') {
        return Err(format!("{path} is not a path relative to the model"));
    }
    if path.chars().any(char::is_control) {
        return Err(format!("{path:?} has control characters in it"));
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or_else(|| format!("{path} leads out of the folder it has to stay in"))?;
            }
            // Windows drops dots and spaces at the end, so ".. " would be a way out.
            _ if part.trim_end_matches(['.', ' ']).len() != part.len() || is_device(part) => {
                return Err(format!("{path} is not the name of a file on every system"));
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() { Err("an empty path".into()) } else { Ok(parts.join("/")) }
}

/// Undoes `%20` and its like.
pub fn percent_decoded(uri: &str) -> Result<String, String> {
    let mut bytes = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        if first != b'%' {
            bytes.push(first);
            continue;
        }
        let code = after
            .get(..2)
            .and_then(|d| std::str::from_utf8(d).ok())
            .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        let code = code.and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(code.ok_or_else(|| format!("{uri} has a % that stands for nothing"))?);
        rest = &after[2..];
    }
    String::from_utf8(bytes).map_err(|_| format!("{uri} is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_folder() {
        for (path, clean) in [
            ("a.bin", "a.bin"),
            ("./textures\\wall 1.png", "textures/wall 1.png"),
            ("a/../b//c.png", "b/c.png"),
            ("...a", "...a"),
            ("console.png", "console.png"),
        ] {
            assert_eq!(inside("", path).as_deref(), Ok(clean));
        }
        for path in [
            "",
            ".",
            "a/..",
            "..",
            "../a.bin",
            "a/../../b",
            "..\\a",
            "/etc/passwd",
            "\\\\server\\share\\a",
            "C:\\a",
            "C:a",
            "file:///a",
            "http://x/a",
            "a.png:hidden",
            "a\0b",
            "a/.. /../b",
            "x/NUL",
            "com1.png",
            "aux",
            "Lpt\u{b9}.bin",
            "a. ",
        ] {
            assert!(inside("", path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn a_folder_can_be_left_but_not_the_project() {
        for (path, clean) in [
            ("a.png", "art/models/a.png"),
            ("../textures/a.png", "art/textures/a.png"),
            ("..\\..\\a.png", "a.png"),
            ("../../art/models/../a.png", "art/a.png"),
        ] {
            assert_eq!(inside("art/models", path).as_deref(), Ok(clean));
        }
        for path in [
            "../../..",
            "../../../a.png",
            "../../..\\..\\a.png",
            "../../a/../../b",
            "/a.png",
            "../..",
            "x/../../../../y",
        ] {
            assert!(inside("art/models", path).is_err(), "{path}");
        }
    }

    #[test]
    fn percent_signs_are_undone_before_the_path_is_checked() {
        assert_eq!(percent_decoded("a%20b%c3%a9").as_deref(), Ok("a b\u{e9}"));
        assert!(inside("", &percent_decoded("%2e%2E%2fa").unwrap()).is_err());
        for uri in ["a%", "a%2", "a%zz", "%+1", "%ff"] {
            assert!(percent_decoded(uri).is_err(), "{uri}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_folder_gives_its_own_files_only() {
        let root = std::env::temp_dir().join(format!("horizon-import-test-{}", std::process::id()));
        let folder = root.join("model");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(root.join("secret"), "secret").unwrap();
        std::fs::write(folder.join("sub/a.bin"), "abc").unwrap();
        let files = FolderFiles::new(&folder).unwrap();
        let read = files.read("sub/a.bin");
        let project = FolderFiles::in_project(&root, "model/a.obj").unwrap();
        assert_eq!((project.folder(), project.read("model/sub/a.bin").unwrap()), ("model", b"abc".to_vec()));
        assert_eq!(project.read("secret").unwrap(), b"secret");
        assert!(project.read("../secret").is_err() && FolderFiles::in_project(&root, "../a.obj").is_err());
        let outside = [files.read("../secret"), files.read(root.join("secret").to_str().unwrap()), files.read("sub")];
        #[cfg(unix)]
        let link = {
            std::os::unix::fs::symlink(root.join("secret"), folder.join("link")).unwrap();
            files.read("link")
        };
        #[cfg(windows)]
        // Making links needs a right that not every account has.
        let link = match std::os::windows::fs::symlink_file(root.join("secret"), folder.join("link")) {
            Ok(()) => files.read("link"),
            Err(e) => Err(e),
        };
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(read.unwrap(), b"abc");
        assert!(outside.iter().all(Result::is_err) && link.is_err());
    }
}
