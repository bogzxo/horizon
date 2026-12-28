//! Finds `dxcompiler.dll`, the DirectX shader compiler that DX12 needs for mesh shaders and 64-bit
//! atomics. Only [`GraphicsDevice::instance_3d`](crate::GraphicsDevice::instance_3d) looks for it.
//!
//! wgpu gives up the whole DX12 backend when it is told of a file it cannot load. A candidate is
//! therefore looked at before its path is handed over, and `instance_3d` starts again without the file
//! if DX12 is still missing.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const FILE: &str = "dxcompiler.dll";
/// Names the file, or the folder it lies in.
const OVERRIDE: &str = "HORIZON_DXC";

/// Why DX12 draws no 3D: whether the last instance for 3D was made without the compiler.
static IS_MISSING: AtomicBool = AtomicBool::new(false);

pub(crate) fn note(is_there: bool) {
    IS_MISSING.store(!is_there, Ordering::Relaxed);
}

/// What to tell somebody whose program has no compiler, `None` if it has one.
pub(crate) fn what_is_missing() -> Option<String> {
    let folder = || std::env::current_exe().ok()?.parent().map(|folder| folder.display().to_string());
    IS_MISSING.load(Ordering::Relaxed).then(|| match folder() {
        Some(folder) => format!("{FILE} is missing or damaged. It belongs in {folder}"),
        None => format!("{FILE} is missing or damaged. It belongs beside the program"),
    })
}

/// Beside the program, then `HORIZON_DXC`, then the copy in `vendor` for debug builds.
pub(crate) fn find() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|program| Some(program.parent()?.join(FILE)));
    let named = std::env::var_os(OVERRIDE)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    first_usable([beside, named, vendored()].into_iter().flatten())
}

/// The copy in the source tree. Its path is left out of programs that are built to be shipped, and tests always have it.
pub(crate) fn vendored() -> Option<PathBuf> {
    #[cfg(all(any(debug_assertions, test), target_arch = "x86_64"))]
    return Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/dxc/x64").join(FILE));
    #[cfg(not(all(any(debug_assertions, test), target_arch = "x86_64")))]
    return None;
}

/// The first candidate that is a library for this processor, as an absolute path: Windows searches
/// other folders for a relative one.
pub(crate) fn first_usable(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find_map(|path| {
        let path = if path.is_dir() { path.join(FILE) } else { path };
        let path = std::path::absolute(path).ok()?;
        // wgpu takes the path as text.
        (path.to_str().is_some() && is_library(&path)).then_some(path)
    })
}

/// Reads the header of a Windows library and compares its processor with ours.
fn is_library(path: &Path) -> bool {
    let machine: u16 = if cfg!(target_arch = "x86_64") {
        0x8664
    } else if cfg!(target_arch = "aarch64") {
        0xaa64
    } else {
        return false;
    };
    let read = || -> std::io::Result<bool> {
        let mut file = std::fs::File::open(path)?;
        let mut dos = [0u8; 64];
        file.read_exact(&mut dos)?;
        if !dos.starts_with(b"MZ") {
            return Ok(false);
        }
        let header = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
        file.seek(SeekFrom::Start(header.into()))?;
        let mut pe = [0u8; 6];
        file.read_exact(&mut pe)?;
        Ok(pe.starts_with(b"PE\0\0") && u16::from_le_bytes([pe[4], pe[5]]) == machine)
    };
    read().unwrap_or(false)
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_broken_file_is_passed_over() {
        let folder = std::env::temp_dir().join(format!("horizon-dxc-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let text = folder.join("text.dll");
        std::fs::write(&text, b"MZ, but not a library").unwrap();
        let empty = folder.join("empty.dll");
        std::fs::write(&empty, b"").unwrap();
        let bad = || [folder.join("missing.dll"), text.clone(), empty.clone(), folder.clone()];

        assert_eq!(first_usable(bad()), None);
        // Only a debug build carries the vendored files, a release build takes the ones beside the program.
        let Some(vendored) = vendored() else {
            assert!(!cfg!(debug_assertions), "a debug build has the vendored compiler");
            return;
        };
        assert_eq!(
            first_usable(bad().into_iter().chain([vendored.clone()])),
            Some(std::path::absolute(&vendored).unwrap())
        );
        // A folder stands for the file in it.
        let found = first_usable([vendored.parent().unwrap().to_path_buf()]).unwrap();
        assert!(found.ends_with(FILE) && found.is_absolute());

        for file in [text, empty] {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
    }
}
