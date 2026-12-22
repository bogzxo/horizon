//! Android APK asset reading as a [`horizon_content::ContentSource`].
//!
//! C# reference: `Horizon.Platform.Android/Content/{AndroidContent,AssetIndex,AssetStream,NativeAssets}.cs`.
//! Assets are read in place from the APK via `android-activity`'s safe `AssetManager` (no unpacking).
//! Paths follow the same rules as every other content source: relative, forward-slash, case-sensitive
//! on every host, no traversal outside the root, no rooted/Windows-drive paths, and no NUL bytes.
//!
//! # Differences from C#
//!
//! - **Directory enumeration.** C# `AssetIndex` calls Java's `AssetManager.list()`, which yields both
//!   files and subdirectories. Pure safe `android-activity` 0.6 wraps NDK `AAssetManager_openDir`,
//!   which lists **files** directly inside a folder and does not report subdirectory names. To recover
//!   full nested-directory discovery without JNI or `unsafe`, [`AndroidAssetSource::open`] also
//!   reads Horizon's packaged line-delimited manifest ([`ASSET_MANIFEST`] at the APK assets root, or
//!   `<root>/manifest.txt` when present, matching `horizon_content::fetch::FetchSource::fetch_manifest`
//!   and `web/canvas/manifest.txt`) and validates every entry inside the configured roots. When no
//!   manifest is packaged, it falls back to `open_dir` (top-level files) plus direct
//!   `AssetManager::open` probes for nested [`ContentSource::exists`] and [`ContentSource::open_read`].
//!   A present manifest that is malformed, escapes root, or exceeds [`MAX_MANIFEST_ENTRIES`] fails
//!   loudly instead of silently dropping or exposing paths.
//! - **Streaming vs owned reads.** `ndk::asset::Asset` is not `Send`, whereas
//!   [`ContentSource::open_read`] returns `Box<dyn Read + Send>`. For uncompressed APK entries,
//!   [`Asset::open_file_descriptor`](https://docs.rs/ndk/latest/ndk/asset/struct.Asset.html#method.open_file_descriptor)
//!   gives an independent `OwnedFd` wrapped in a bounded `std::fs::File::take(size)`, yielding a lazy,
//!   zero-copy `Send` reader while dropping `AAsset` immediately. For compressed entries where no fd
//!   can be opened, the asset is inflated once into an owned `io::Cursor<Vec<u8>>` (`Send`).
//! - **No `unsafe` code.** The crate forbids `unsafe`; all calls go through safe `android-activity`
//!   and `ndk` wrappers. `android-activity` retains a global JNI reference to the application's
//!   `AssetManager` for the lifetime of the process, matching C# `AndroidContent`.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::sync::Arc;
use std::time::SystemTime;

use horizon_content::paths::{is_rooted, is_under_dir, is_within_dir, matches_pattern, normalize_relative, parent_of};
#[cfg(target_os = "android")]
use horizon_content::source::next_source_id;
use horizon_content::{ContentError, ContentSource};

/// Default APK asset roots indexed for Horizon games (matches C# `AndroidContent.DefaultRoots`).
pub const DEFAULT_ROOTS: &[&str] = &["Assets", "shaders"];

/// Default packaged manifest file name matching `horizon_content::fetch::FetchSource::fetch_manifest`
/// and `web/canvas/manifest.txt` (one relative path per line, `#` starts a comment).
pub const ASSET_MANIFEST: &str = "manifest.txt";

/// Maximum entries accepted from a packaged asset manifest (matches `FetchLimits::default()`).
pub const MAX_MANIFEST_ENTRIES: usize = 10_000;

/// Sorted, case-sensitive file index with inferred parent directories (matches C# `AssetIndex` /
/// `IndexedContent`).
///
/// Empty folders are not indexed: a directory exists only when at least one indexed file lives
/// beneath it (or when it is the empty root `""`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetIndex {
    files: Vec<String>,
    dirs: BTreeSet<String>,
}

impl Default for AssetIndex {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            dirs: BTreeSet::from([String::new()]),
        }
    }
}

impl AssetIndex {
    /// Builds an index from logical asset paths. Every path is normalized and validated; invalid
    /// paths (traversal, rooted, drive-prefixed, or NUL-containing) return an error. Empty paths
    /// are ignored because the root itself is always a directory.
    pub fn from_paths<I, S>(paths: I) -> Result<Self, ContentError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut files = Vec::new();
        let mut dirs = BTreeSet::from([String::new()]);
        for raw in paths {
            let normalized = normalize_asset_path(raw.as_ref())?;
            if normalized.is_empty() {
                continue;
            }
            let mut dir = parent_of(&normalized);
            loop {
                if !dirs.insert(dir.to_owned()) || dir.is_empty() {
                    break;
                }
                dir = parent_of(dir);
            }
            files.push(normalized);
        }
        files.sort();
        files.dedup();
        Ok(Self { files, dirs })
    }

    /// Builds an index from a packaged `manifest.txt` listing (one relative path per line, `#`
    /// starts a comment). Infers all parent directories so nested `enumerate_files` and
    /// `enumerate_dirs` match C# `IndexedContent`.
    pub fn from_manifest(text: &str) -> Result<Self, ContentError> {
        Self::from_paths(parse_manifest(text)?)
    }

    /// Every indexed file path, sorted ordinally in canonical forward-slash form.
    #[must_use]
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// Number of indexed files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether no files are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Exact case-sensitive membership check for a canonical path.
    #[must_use]
    pub fn has_file(&self, canonical: &str) -> bool {
        self.files
            .binary_search_by(|path| path.as_str().cmp(canonical))
            .is_ok()
    }

    /// Exact case-sensitive directory check for a canonical path (`""` is always a directory).
    #[must_use]
    pub fn has_dir(&self, canonical: &str) -> bool {
        self.dirs.contains(canonical)
    }

    /// Lists indexed files matching a case-sensitive Win32 wildcard `pattern` against the file
    /// name only (`*.*` matches everything), matching C# `IndexedContent.EnumerateFiles`.
    #[must_use]
    pub fn enumerate_files(&self, canonical_dir: &str, pattern: &str, recursive: bool) -> Vec<String> {
        if !self.has_dir(canonical_dir) {
            return Vec::new();
        }
        self.files
            .iter()
            .filter(|path| {
                let inside = if recursive {
                    is_under_dir(path, canonical_dir)
                } else {
                    is_within_dir(path, canonical_dir)
                };
                if !inside {
                    return false;
                }
                let name = path.rsplit('/').next().unwrap_or(path.as_str());
                matches_pattern(pattern, name)
            })
            .cloned()
            .collect()
    }

    /// Lists direct child directories of `canonical_dir`, sorted ordinally, matching C#
    /// `IndexedContent.EnumerateDirectories`.
    #[must_use]
    pub fn enumerate_dirs(&self, canonical_dir: &str) -> Vec<String> {
        if !self.has_dir(canonical_dir) {
            return Vec::new();
        }
        self.dirs
            .iter()
            .filter(|dir| !dir.is_empty() && is_within_dir(dir, canonical_dir))
            .cloned()
            .collect()
    }
}

/// Parses a packaged `manifest.txt` (one relative path per line, `#` comments and blank lines
/// ignored), matching `horizon_content::fetch::FetchSource::fetch_manifest`. Rejects entries that
/// escape the root, are rooted/drive-prefixed, contain NUL bytes, or exceed
/// [`MAX_MANIFEST_ENTRIES`].
pub fn parse_manifest(text: &str) -> Result<Vec<String>, ContentError> {
    let mut entries = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let normalized = normalize_asset_path(line)?;
        if normalized.is_empty() {
            continue;
        }
        if entries.len() >= MAX_MANIFEST_ENTRIES {
            return Err(ContentError::InvalidData(format!(
                "Asset manifest lists more than {MAX_MANIFEST_ENTRIES} entries."
            )));
        }
        entries.push(normalized);
    }
    entries.sort();
    entries.dedup();
    Ok(entries)
}

/// Normalizes and validates a logical APK asset path.
///
/// Rejects NUL bytes, rooted paths (`/`, `\`, Windows drive prefixes like `C:`), and `..`
/// segments that leave the assets root. Forward slashes are used everywhere and the result is
/// case-sensitive.
pub fn normalize_asset_path(path: &str) -> Result<String, ContentError> {
    if path.contains('\0') {
        return Err(ContentError::invalid_path(
            path,
            "An asset path cannot contain NUL bytes.",
        ));
    }
    if path.is_empty() {
        return Ok(String::new());
    }
    if is_rooted(path) {
        return Err(ContentError::invalid_path(
            path,
            "A package path must be relative.",
        ));
    }
    normalize_relative(path)
}

/// Normalizes configured APK asset roots (matches C# `AndroidContent.Open`), trimming leading and
/// trailing slashes while rejecting NUL bytes, drive prefixes, and `..` traversal. Empty entries are
/// skipped and duplicates are removed preserving order.
pub fn normalize_roots(roots: Option<&[&str]>) -> Result<Vec<String>, ContentError> {
    let raw_roots = roots.unwrap_or(DEFAULT_ROOTS);
    let mut out = Vec::new();
    for raw in raw_roots {
        if raw.contains('\0') {
            return Err(ContentError::invalid_path(
                raw,
                "An asset root cannot contain NUL bytes.",
            ));
        }
        let trimmed = raw.replace('\\', "/");
        let trimmed = trimmed.trim_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let normalized = normalize_asset_path(trimmed)?;
        if normalized.is_empty() || out.iter().any(|existing| existing == &normalized) {
            continue;
        }
        out.push(normalized);
    }
    Ok(out)
}

/// Whether a canonical non-empty asset path is equal to or nested beneath any configured root.
#[must_use]
pub fn is_within_roots(canonical: &str, roots: &[String]) -> bool {
    if canonical.is_empty() {
        return false;
    }
    roots
        .iter()
        .any(|root| canonical == root.as_str() || is_under_dir(canonical, root))
}

/// Read-only content source backed by Android's APK `AssetManager`.
#[derive(Clone)]
pub struct AndroidAssetSource {
    #[cfg(target_os = "android")]
    app: winit::platform::android::activity::AndroidApp,
    roots: Vec<String>,
    index: Arc<AssetIndex>,
    source_id: u64,
}

impl std::fmt::Debug for AndroidAssetSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidAssetSource")
            .field("source_id", &self.source_id)
            .field("roots", &self.roots)
            .field("files", &self.index.len())
            .finish_non_exhaustive()
    }
}

impl AndroidAssetSource {
    /// Indexes APK assets under `roots` (or [`DEFAULT_ROOTS`]), also reading [`ASSET_MANIFEST`]
    /// (at the assets root or `<root>/manifest.txt`) when packaged so nested directories are
    /// discoverable without JNI.
    ///
    /// Call on a thread attached to the Android/Java VM (the `android_main` thread), matching C#
    /// `AndroidContent.Open`.
    #[cfg(target_os = "android")]
    pub fn open(
        app: winit::platform::android::activity::AndroidApp,
        roots: Option<&[&str]>,
    ) -> Result<Self, ContentError> {
        Self::open_inner(app, roots, None)
    }

    /// Like [`Self::open`], reading nested-directory entries from the explicit packaged
    /// `manifest_path` (normalized and validated against traversal/rooted paths). A missing
    /// manifest falls back to `open_dir` discovery; a malformed manifest returns an error.
    #[cfg(target_os = "android")]
    pub fn open_with_manifest(
        app: winit::platform::android::activity::AndroidApp,
        roots: Option<&[&str]>,
        manifest_path: &str,
    ) -> Result<Self, ContentError> {
        let manifest = normalize_asset_path(manifest_path)?;
        if manifest.is_empty() {
            return Err(ContentError::invalid_path(
                manifest_path,
                "An asset manifest path cannot be empty.",
            ));
        }
        Self::open_inner(app, roots, Some(manifest))
    }

    #[cfg(target_os = "android")]
    fn open_inner(
        app: winit::platform::android::activity::AndroidApp,
        roots: Option<&[&str]>,
        explicit_manifest: Option<String>,
    ) -> Result<Self, ContentError> {
        let roots = normalize_roots(roots)?;
        let index = build_index(&app, &roots, explicit_manifest.as_deref())?;
        Ok(Self {
            app,
            roots,
            index: Arc::new(index),
            source_id: next_source_id(),
        })
    }

    /// Always returns an error off Android, where no APK `AssetManager` exists.
    #[cfg(not(target_os = "android"))]
    pub fn open(roots: Option<&[&str]>) -> Result<Self, ContentError> {
        let _ = normalize_roots(roots)?;
        Err(ContentError::io(
            "<android assets>",
            "Android APK assets are unavailable on this platform",
        ))
    }

    /// Always returns an error off Android after validating `roots` and `manifest_path`.
    #[cfg(not(target_os = "android"))]
    pub fn open_with_manifest(
        roots: Option<&[&str]>,
        manifest_path: &str,
    ) -> Result<Self, ContentError> {
        let _ = normalize_roots(roots)?;
        let manifest = normalize_asset_path(manifest_path)?;
        if manifest.is_empty() {
            return Err(ContentError::invalid_path(
                manifest_path,
                "An asset manifest path cannot be empty.",
            ));
        }
        Err(ContentError::io(
            "<android assets>",
            "Android APK assets are unavailable on this platform",
        ))
    }

    /// Configured asset roots in normalized forward-slash form.
    #[must_use]
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// The file/directory index built at open time.
    #[must_use]
    pub fn index(&self) -> &AssetIndex {
        &self.index
    }

    #[cfg(target_os = "android")]
    fn can_probe(&self, canonical: &str) -> bool {
        self.index.has_file(canonical) || is_within_roots(canonical, &self.roots)
    }

    #[cfg(not(target_os = "android"))]
    fn can_probe(&self, canonical: &str) -> bool {
        self.index.has_file(canonical)
    }
}

impl ContentSource for AndroidAssetSource {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        let canonical = normalize_asset_path(path)?;
        if canonical.is_empty() || !self.can_probe(&canonical) {
            return Err(ContentError::not_found(path).into());
        }
        #[cfg(target_os = "android")]
        {
            open_asset_reader(&self.app, path, &canonical)
        }
        #[cfg(not(target_os = "android"))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Android APK assets are unavailable on this platform",
            ))
        }
    }

    fn exists(&self, path: &str) -> bool {
        let Ok(canonical) = normalize_asset_path(path) else {
            return false;
        };
        if self.index.has_file(&canonical) {
            return true;
        }
        #[cfg(target_os = "android")]
        {
            is_within_roots(&canonical, &self.roots) && is_asset_file(&self.app, &canonical)
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }

    fn dir_exists(&self, path: &str) -> bool {
        normalize_asset_path(path).is_ok_and(|canonical| self.index.has_dir(&canonical))
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        let Ok(canonical_dir) = normalize_asset_path(directory) else {
            return Vec::new();
        };
        self.index.enumerate_files(&canonical_dir, pattern, recursive)
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        let Ok(canonical_dir) = normalize_asset_path(directory) else {
            return Vec::new();
        };
        self.index.enumerate_dirs(&canonical_dir)
    }

    fn resolve_path(&self, path: &str) -> String {
        normalize_asset_path(path).unwrap_or_else(|_| path.to_owned())
    }

    fn source_id(&self) -> u64 {
        self.source_id
    }

    fn last_write_time_utc(&self, _path: &str) -> Option<SystemTime> {
        // APK content is immutable while the app runs (C# DateTime.MinValue equivalent).
        None
    }
}

#[cfg(target_os = "android")]
fn c_path(path: &str) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(path)
        .map_err(|_| ContentError::invalid_path(path, "An asset path cannot contain NUL bytes.").into())
}

#[cfg(target_os = "android")]
fn read_manifest_if_present(
    app: &winit::platform::android::activity::AndroidApp,
    manifest_path: &str,
    roots: &[String],
    paths: &mut Vec<String>,
) -> Result<bool, ContentError> {
    let Ok(c_manifest) = c_path(manifest_path) else {
        return Err(ContentError::invalid_path(
            manifest_path,
            "An asset manifest path cannot contain NUL bytes.",
        ));
    };
    let Some(mut asset) = app.asset_manager().open(&c_manifest) else {
        return Ok(false);
    };
    let mut text = String::new();
    asset
        .read_to_string(&mut text)
        .map_err(|e| ContentError::io(manifest_path, e.to_string()))?;
    for entry in parse_manifest(&text)? {
        if is_within_roots(&entry, roots) {
            paths.push(entry);
        }
    }
    Ok(true)
}

#[cfg(target_os = "android")]
fn build_index(
    app: &winit::platform::android::activity::AndroidApp,
    roots: &[String],
    explicit_manifest: Option<&str>,
) -> Result<AssetIndex, ContentError> {
    let mut paths = Vec::new();
    if let Some(manifest) = explicit_manifest {
        read_manifest_if_present(app, manifest, roots, &mut paths)?;
    } else {
        // Check root manifest first, then optional per-root `<root>/manifest.txt` catalogs.
        read_manifest_if_present(app, ASSET_MANIFEST, roots, &mut paths)?;
        for root in roots {
            let scoped = format!("{root}/{ASSET_MANIFEST}");
            read_manifest_if_present(app, &scoped, roots, &mut paths)?;
        }
    }

    let manager = app.asset_manager();
    for root in roots {
        let Ok(c_root) = c_path(root) else {
            return Err(ContentError::invalid_path(
                root,
                "An asset root cannot contain NUL bytes.",
            ));
        };
        let mut saw_entry = false;
        if let Some(dir) = manager.open_dir(&c_root) {
            for entry in dir {
                let name = entry.to_string_lossy();
                if name.is_empty() {
                    continue;
                }
                saw_entry = true;
                paths.push(format!("{root}/{name}"));
            }
        }
        // If open_dir yielded nothing, the root itself may be a single file (matches C# AssetIndex).
        if !saw_entry && manager.open(&c_root).is_some() {
            paths.push(root.clone());
        }
    }
    AssetIndex::from_paths(paths)
}

#[cfg(target_os = "android")]
fn is_asset_file(app: &winit::platform::android::activity::AndroidApp, canonical: &str) -> bool {
    let Ok(c) = c_path(canonical) else {
        return false;
    };
    // ndk::asset::AssetManager::open uses AASSET_MODE_STREAMING, avoiding full inflation for a probe.
    app.asset_manager().open(&c).is_some()
}

#[cfg(target_os = "android")]
fn open_asset_reader(
    app: &winit::platform::android::activity::AndroidApp,
    requested: &str,
    canonical: &str,
) -> io::Result<Box<dyn Read + Send>> {
    use std::io::Seek;

    let c = c_path(canonical)?;
    let mut asset = app
        .asset_manager()
        .open(&c)
        .ok_or_else(|| ContentError::not_found(requested))?;

    // Prefer a lazy, bounded OwnedFd reader for uncompressed APK assets: the fd is independent of
    // AAsset (dropped immediately here) and Send across threads with zero copying.
    if let Ok(opened) = asset.open_file_descriptor() {
        let mut file = std::fs::File::from(opened.fd);
        file.seek(io::SeekFrom::Start(opened.offset as u64))?;
        return Ok(Box::new(file.take(opened.size as u64)));
    }

    // Compressed APK entries cannot provide a direct fd and ndk::asset::Asset is not Send.
    // Inflate once into an owned buffer so cross-thread reads stay safe and O(n).
    let mut buf = Vec::new();
    asset.read_to_end(&mut buf)?;
    Ok(Box::new(io::Cursor::new(buf)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_content_source<T: ContentSource + Send + Sync>() {}

    fn sample_index() -> AssetIndex {
        AssetIndex::from_paths([
            "Assets/data/moves.hor",
            "Assets/data/rules.hor",
            "Assets/data/deep/inner.hor",
            "Assets/readme",
            "shaders/a.slang",
        ])
        .unwrap()
    }

    #[test]
    fn android_asset_source_is_send_sync_content_source() {
        assert_content_source::<AndroidAssetSource>();
    }

    #[test]
    fn normalize_asset_path_handles_slashes_dots_and_empty() {
        assert_eq!(normalize_asset_path("Assets\\data\\moves.hor").unwrap(), "Assets/data/moves.hor");
        assert_eq!(
            normalize_asset_path("./Assets//data/./deep/../moves.hor").unwrap(),
            "Assets/data/moves.hor"
        );
        assert_eq!(normalize_asset_path("Assets/maps/../data/moves.hor").unwrap(), "Assets/data/moves.hor");
        assert_eq!(normalize_asset_path("").unwrap(), "");
    }

    #[test]
    fn normalize_asset_path_rejects_traversal_rooted_drives_and_nul() {
        for bad in [
            "../outside.hor",
            "Assets/../../outside.hor",
            "/etc/passwd",
            "\\windows\\system32\\cmd.exe",
            "C:\\Users\\secret.txt",
            "C:/data/data/app/files/save.json",
            "Assets/a\0b.png",
            "..",
        ] {
            let err = normalize_asset_path(bad).expect_err(&format!("expected rejection for {bad:?}"));
            assert!(matches!(err, ContentError::InvalidPath { .. }), "{bad:?} -> {err:?}");
        }
    }

    #[test]
    fn normalize_roots_trims_dedups_and_rejects_escape() {
        let roots = normalize_roots(Some(&["/Assets/", "shaders", "Assets", "", "foo\\bar/"])).unwrap();
        assert_eq!(roots, vec!["Assets", "shaders", "foo/bar"]);
        assert_eq!(normalize_roots(None).unwrap(), vec!["Assets", "shaders"]);
        assert!(normalize_roots(Some(&["../secret"])).is_err());
        assert!(normalize_roots(Some(&["C:/Windows"])).is_err());
        assert!(normalize_roots(Some(&["Assets\0bad"])).is_err());
    }

    #[test]
    fn is_within_roots_respects_segment_boundaries() {
        let roots = vec!["Assets".to_owned(), "shaders".to_owned()];
        assert!(is_within_roots("Assets", &roots));
        assert!(is_within_roots("Assets/data/moves.hor", &roots));
        assert!(is_within_roots("shaders/a.slang", &roots));
        assert!(!is_within_roots("Assets2/other.hor", &roots));
        assert!(!is_within_roots("other/secret.txt", &roots));
        assert!(!is_within_roots("", &roots));
    }

    #[test]
    fn index_is_case_sensitive_and_reports_missing_honestly() {
        let index = sample_index();
        assert!(index.has_file("Assets/data/moves.hor"));
        assert!(!index.has_file("assets/data/moves.hor"));
        assert!(!index.has_file("Assets/data/nope.hor"));
        assert!(!index.has_file("Assets/data"));
        assert!(index.has_dir(""));
        assert!(index.has_dir("Assets/data/deep"));
        assert!(!index.has_dir("ASSETS/data"));
        assert!(!index.has_dir("Assets/data/moves.hor"));
        assert!(!index.has_dir("Assets/nope"));
        assert!(index.enumerate_files("Assets/nope", "*", false).is_empty());
        assert!(index.enumerate_dirs("Assets/nope").is_empty());
    }

    #[test]
    fn index_enumeration_matches_csharp_content_source_tests_vectors() {
        let index = sample_index();
        assert_eq!(
            index.enumerate_files("Assets/data", "*.hor", false),
            vec!["Assets/data/moves.hor", "Assets/data/rules.hor"]
        );
        assert_eq!(
            index.enumerate_files("Assets/data", "*.hor", true),
            vec![
                "Assets/data/deep/inner.hor",
                "Assets/data/moves.hor",
                "Assets/data/rules.hor",
            ]
        );
        assert_eq!(
            index.enumerate_files("Assets/data", "moves.*", false),
            vec!["Assets/data/moves.hor"]
        );
        assert!(index.enumerate_files("Assets/data", "*.HOR", false).is_empty());
        assert_eq!(
            index.enumerate_files("Assets", "*.*", false),
            vec!["Assets/readme"]
        );
        assert_eq!(index.enumerate_dirs(""), vec!["Assets", "shaders"]);
        assert_eq!(index.enumerate_dirs("Assets"), vec!["Assets/data"]);
        assert_eq!(index.enumerate_dirs("Assets/data"), vec!["Assets/data/deep"]);
        assert_eq!(index.enumerate_files("", "*", true).len(), 5);
    }

    #[test]
    fn index_deduplicates_normalizes_and_rejects_bad_paths() {
        let index = AssetIndex::from_paths([
            "shaders\\b.slang",
            "Assets/./a.png",
            "Assets/a.png",
            "",
        ])
        .unwrap();
        assert_eq!(index.files(), &["Assets/a.png", "shaders/b.slang"]);
        assert_eq!(index.len(), 2);
        assert!(!index.is_empty());
        assert!(AssetIndex::from_paths(["../escape.txt"]).is_err());
        assert!(AssetIndex::from_paths(["/abs/file.txt"]).is_err());
    }

    #[test]
    fn index_empty_has_only_root_directory() {
        let index = AssetIndex::default();
        assert!(index.is_empty());
        assert!(index.has_dir(""));
        assert!(!index.has_dir("Assets"));
        assert!(index.enumerate_dirs("").is_empty());
        assert!(index.enumerate_files("", "*", true).is_empty());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn open_fails_cleanly_off_android_and_validates_roots() {
        let err = AndroidAssetSource::open(None).expect_err("not android");
        assert!(matches!(err, ContentError::Io { .. }));
        let err = AndroidAssetSource::open(Some(&["../escape"])).expect_err("bad root");
        assert!(matches!(err, ContentError::InvalidPath { .. }));
    }
}
