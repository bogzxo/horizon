//! Explicit grants for individual names. No server string is ever used as a filesystem path.
use super::*;
use horizon_tooling::{ResourceOperation as Op, lsp_features::WorkspaceStep, path_from_uri};
use std::collections::{BTreeMap, HashSet};
type Files = BTreeMap<String, Option<String>>;
type Error = WorkspaceEditError;
fn fail(reason: &str) -> Error {
    Error::ResourceOperation(reason.to_owned())
}

/// UTF-8 files in an application-owned workspace. None grants an absent destination.
/// Native directories must be private and exclusively controlled by the caller.
pub struct WorkspaceFiles {
    files: Files,
    #[cfg(not(target_arch = "wasm32"))]
    disk: Option<disk::Directory>,
}
impl WorkspaceFiles {
    pub fn memory(files: BTreeMap<String, Option<String>>) -> Result<Self, Error> {
        let mut names = HashSet::new();
        for key in files.keys() {
            if key.is_empty()
                || key.contains('\\')
                || key.split('/').any(|s| matches!(s, "." | ".."))
                || !names.insert(path_key(key))
            {
                return Err(fail("invalid or duplicate grant"));
            }
        }
        Ok(Self {
            files,
            #[cfg(not(target_arch = "wasm32"))]
            disk: None,
        })
    }
    pub fn contents(&self, path: &str) -> Option<&str> {
        self.files.get(path)?.as_deref()
    }
    pub(super) fn plan(
        &self,
        edit: &WorkspaceEdit,
        closed: &[String],
        encoding: PositionEncodingKind,
        open: impl Fn(&str) -> bool,
    ) -> Result<Files, Error> {
        let mut files = self.files.clone();
        let mut seen = HashSet::new();
        let mut ops = 0;
        let key = |uri: &str| {
            let name = path_from_uri(uri)
                .map(|n| n.replace('\\', "/"))
                .filter(|n| self.files.contains_key(n) && !open(n))
                .ok_or_else(|| fail("resource outside grant or open in editor"))?;
            Ok::<_, Error>(name)
        };
        let steps = if edit.order.is_empty() && edit.operations.is_empty() {
            edit.edits
                .keys()
                .cloned()
                .map(WorkspaceStep::Text)
                .collect::<Vec<_>>()
        } else {
            edit.order.clone()
        };
        for step in steps {
            match step {
                WorkspaceStep::Text(path) => {
                    if !seen.insert(path.clone()) || !edit.edits.contains_key(&path) {
                        return Err(fail("duplicate or missing text change"));
                    }
                    if !closed.contains(&path) {
                        continue;
                    }
                    if edit.versions.contains_key(&path) {
                        return Err(Error::Stale { path });
                    }
                    let lookup = path.replace('\\', "/");
                    let src = files
                        .get_mut(&lookup)
                        .and_then(Option::as_mut)
                        .ok_or_else(|| fail("text target absent or outside grant"))?;
                    let plain = src.strip_prefix('\u{feff}').unwrap_or(src);
                    let mut doc = horizon_text::TextDocument::from_text(plain);
                    if doc.text().replace("\n", doc.line_ending_text()) != plain {
                        return Err(fail("mixed line endings"));
                    }
                    let changes = convert::text_edits(&doc, &edit.edits[&path], encoding)
                        .map_err(|reason| Error::Invalid { path, reason })?;
                    if !doc.apply_edits(&changes) {
                        return Err(fail("invalid closed document edits"));
                    }
                    *src = format!(
                        "{}{}",
                        if src.starts_with('\u{feff}') {
                            "\u{feff}"
                        } else {
                            ""
                        },
                        doc.text().replace("\n", doc.line_ending_text())
                    );
                }
                WorkspaceStep::Resource { index, ignore } => {
                    if index != ops {
                        return Err(fail("invalid resource order"));
                    }
                    ops += 1;
                    match edit
                        .operations
                        .get(index)
                        .ok_or_else(|| fail("missing operation"))?
                    {
                        Op::Create { uri, overwrite } => {
                            let dst = key(uri)?;
                            if files[&dst].is_some() && !overwrite {
                                if ignore {
                                    continue;
                                }
                                return Err(fail("create target exists"));
                            }
                            files.insert(dst, Some(String::new()));
                        }
                        Op::Rename {
                            old_uri,
                            new_uri,
                            overwrite,
                        } => {
                            let src = key(old_uri)?;
                            let dst = key(new_uri)?;
                            if src == dst || files[&src].is_none() {
                                return Err(fail("invalid rename source"));
                            }
                            if files[&dst].is_some() && !overwrite {
                                if ignore {
                                    continue;
                                }
                                return Err(fail("rename target exists"));
                            }
                            let value = files.insert(src, None).unwrap();
                            files.insert(dst, value);
                        }
                        Op::Delete { uri, recursive } => {
                            if *recursive {
                                return Err(fail("recursive delete unsupported"));
                            }
                            let src = key(uri)?;
                            if files[&src].is_none() && !ignore {
                                return Err(fail("missing delete target"));
                            }
                            files.insert(src, None);
                        }
                    }
                }
            }
        }
        if seen.len() != edit.edits.len() || ops != edit.operations.len() {
            return Err(fail("incomplete workspace order"));
        }
        Ok(files)
    }
    pub(super) fn publish(&mut self, next: Files) -> Result<(), Error> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(d) = &self.disk {
            d.commit(&self.files, &next)?;
        }
        self.files = next;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use super::*;
    use horizon_tooling::file_uri;
    use std::{
        fs,
        io::{self, Write},
        path::{Path, PathBuf},
    };
    pub(super) struct Directory {
        root: PathBuf,
        paths: BTreeMap<String, PathBuf>,
    }
    fn io_error(e: io::Error) -> Error {
        fail(&e.to_string())
    }
    fn read(path: &Path) -> Result<Option<String>, Error> {
        let meta = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other.map_err(io_error)?,
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(fail("reparse point"));
            }
        }
        if !meta.is_file() || meta.permissions().readonly() {
            return Err(fail("requires writable regular file"));
        }
        fs::read_to_string(path).map(Some).map_err(io_error)
    }
    fn private_root(path: &Path) -> Result<(), Error> {
        for dir in path.ancestors() {
            let meta = fs::symlink_metadata(dir).map_err(io_error)?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(fail("directory reparse point"));
                }
            }
            if !meta.is_dir() {
                return Err(fail("not a private directory"));
            }
        }
        Ok(())
    }
    impl WorkspaceFiles {
        /// Grant only listed leaf names. The host must exclude concurrent writers and
        /// directory replacement for the lifetime of the grant.
        pub fn directory(root: &Path, names: &[&str]) -> Result<Self, Error> {
            if !root.is_absolute() || !fs::symlink_metadata(root).map_err(io_error)?.is_dir() {
                return Err(fail("expected private directory"));
            }
            private_root(root)?;
            let canonical = root.canonicalize().map_err(io_error)?;
            let mut paths = BTreeMap::new();
            let mut files = Files::new();
            for name in names {
                let stem = name
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                if name.is_empty()
                    || name.ends_with(['.', ' '])
                    || name
                        .chars()
                        .any(|c| c.is_control() || "/\\:*?\"<>|~".contains(c))
                    || matches!(
                        stem.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    || stem.starts_with("COM")
                    || stem.starts_with("LPT")
                {
                    return Err(fail("invalid leaf name"));
                }
                // As an edit of a server names it, whatever way the folder was written.
                let key = root.join(name);
                let key = file_uri(key.to_str().ok_or_else(|| fail("non UTF-8 path"))?);
                let key = path_from_uri(&key).ok_or_else(|| fail("invalid leaf name"))?;
                let key = key.replace('\\', "/");
                let path = canonical.join(name);
                if paths.insert(key.clone(), path.clone()).is_some() {
                    return Err(fail("duplicate grant"));
                }
                files.insert(key, read(&path)?);
            }
            let mut grant = Self::memory(files)?;
            grant.disk = Some(Directory {
                root: canonical,
                paths,
            });
            Ok(grant)
        }
    }
    impl Directory {
        pub(super) fn commit(&self, old: &Files, new: &Files) -> Result<(), Error> {
            self.commit_with(old, new, |_| Ok(()))
        }
        pub(super) fn commit_with(
            &self,
            old: &Files,
            new: &Files,
            mut before: impl FnMut(usize) -> Result<(), Error>,
        ) -> Result<(), Error> {
            private_root(&self.root)?;
            let changes: Vec<_> = self
                .paths
                .iter()
                .filter(|(k, _)| old[*k] != new[*k])
                .collect();
            for (k, path) in &self.paths {
                if read(path)? != old[k] {
                    return Err(Error::Stale { path: k.clone() });
                }
            }
            if changes.is_empty() {
                return Ok(());
            }
            let dir = self.root.join(format!(
                ".horizon-edit-{}-{}",
                std::process::id(),
                next_session()
            ));
            fs::create_dir(&dir).map_err(io_error)?;
            let mut journal = Vec::new();
            let result = (|| {
                for (i, (k, _)) in changes.iter().copied().enumerate() {
                    if let Some(text) = &new[k] {
                        let mut out =
                            fs::File::create_new(dir.join(format!("new{i}"))).map_err(io_error)?;
                        out.write_all(text.as_bytes()).map_err(io_error)?;
                        out.sync_all().map_err(io_error)?;
                    }
                }
                for (i, (k, path)) in changes.iter().copied().enumerate() {
                    before(i)?;
                    if read(path)? != old[k] {
                        return Err(Error::Stale { path: k.clone() });
                    }
                    let backup = dir.join(format!("old{i}"));
                    if old[k].is_some() {
                        fs::rename(path, &backup).map_err(io_error)?;
                    }
                    journal.push((path, backup, old[k].is_some(), false));
                    if new[k].is_some() {
                        // Hard-link publication fails if another file already occupies the name.
                        fs::hard_link(dir.join(format!("new{i}")), path).map_err(io_error)?;
                        journal.last_mut().unwrap().3 = true;
                    }
                }
                Ok(())
            })();
            if result.is_err() {
                let mut failed = false;
                for (path, backup, had, installed) in journal.into_iter().rev() {
                    if installed && fs::remove_file(path).is_err() {
                        failed = true;
                        continue;
                    }
                    if had && fs::hard_link(backup, path).is_err() {
                        failed = true;
                    }
                }
                if failed {
                    return Err(fail(&format!(
                        "rollback incomplete, backups retained in {}",
                        dir.display()
                    )));
                }
            }
            for i in 0..changes.len() {
                for prefix in ["old", "new"] {
                    let _ = fs::remove_file(dir.join(format!("{prefix}{i}")));
                }
            }
            let _ = fs::remove_dir(dir);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tooling::ClientLanguage;
    use horizon_tooling::{
        ClientOptions, lsp_features::parse_workspace_edit, lsp_session::client_capabilities,
    };
    use serde_json::json;
    fn language() -> LanguageUi {
        LanguageUi::new(
            Box::new(ClientLanguage::start(ClientOptions::new(
                "test", "rust", "/scratch",
            ))),
            ToolingConfig::default(),
        )
    }
    fn batch(a: &str, b: &str, c: &str) -> WorkspaceEdit {
        parse_workspace_edit(&json!({"documentChanges":[
            {"kind":"rename","oldUri":a,"newUri":b},
            {"textDocument":{"uri":b,"version":null},"edits":[{"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":3}},"newText":"x"}]},
            {"kind":"delete","uri":c},
            {"kind":"create","uri":a},
            {"textDocument":{"uri":a,"version":null},"edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"new"}]}
        ]}))
    }
    #[test]
    fn ordered_grants_require_opt_in_and_reject_escapes_and_duplicates() {
        let mut options = ClientOptions::new("test", "rust", "/scratch");
        assert!(
            client_capabilities(&options)["workspace"]["workspaceEdit"]["resourceOperations"]
                .is_null()
        );
        options.allow_resource_operations = true;
        assert_eq!(
            client_capabilities(&options)["workspace"]["workspaceEdit"]["resourceOperations"],
            json!(["create", "rename", "delete"])
        );
        let mut ui = language();
        let mut editors = BTreeMap::new();
        let edit = batch(
            "file:///scratch/a",
            "file:///scratch/b%20file",
            "file:///scratch/c",
        );
        assert!(ui.apply_workspace_edit(&edit, &mut editors, None).is_err());
        ui.set_workspace_files(Some(
            WorkspaceFiles::memory(BTreeMap::from([
                ("/scratch/a".into(), Some("\u{1f600}b\r\n".into())),
                ("/scratch/b file".into(), None),
                ("/scratch/c".into(), Some("delete".into())),
            ]))
            .unwrap(),
        ));
        for uri in [
            "file:///scratch/../a",
            "file:///scratch/%2e%2e/a",
            "file://remote/share/a",
            "file:///scratch/missing",
        ] {
            let invalid = batch("file:///scratch/a", "file:///scratch/b%20file", uri);
            assert!(
                ui.apply_workspace_edit(&invalid, &mut editors, None)
                    .is_err()
            );
            assert_eq!(
                ui.workspace_files().unwrap().contents("/scratch/a"),
                Some("\u{1f600}b\r\n")
            );
        }
        let doc = json!({"textDocument":{"uri":"file:///scratch/a","version":1},"edits":[]});
        assert!(parse_workspace_edit(&json!({"documentChanges":[doc,doc]})).invalid);
        ui.apply_workspace_edit(&edit, &mut editors, None).unwrap();
        let f = ui.workspace_files().unwrap();
        assert_eq!(f.contents("/scratch/a"), Some("new"));
        assert_eq!(f.contents("/scratch/b file"), Some("\u{1f600}x\r\n"));
        assert_eq!(f.contents("/scratch/c"), None);
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn private_files_publish_and_rollback_after_real_rename() {
        use horizon_tooling::file_uri;
        use std::fs;
        let temp_dir = std::env::temp_dir().canonicalize().unwrap();
        let root = temp_dir.join(format!(
            "horizon-grants-{}-{}",
            std::process::id(),
            next_session()
        ));
        fs::create_dir(&root).unwrap();
        let names = ["a", "b file", "c"];
        let [a, b, c] = names.map(|n| root.join(n));
        fs::write(&a, "\u{1f600}b\r\n").unwrap();
        fs::write(&c, "old").unwrap();
        assert!(WorkspaceFiles::directory(&root, &["../escape"]).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&a, root.join("link")).unwrap();
            assert!(WorkspaceFiles::directory(&root, &["link"]).is_err());
            fs::remove_file(root.join("link")).unwrap();
        }
        let grant = WorkspaceFiles::directory(&root, &names).unwrap();
        let [ua, ub, uc] = [&a, &b, &c].map(|p| file_uri(p.to_str().unwrap()));
        let edit = batch(&ua, &ub, &uc);
        let plan = grant
            .plan(
                &edit,
                &edit.edits.keys().cloned().collect::<Vec<_>>(),
                PositionEncodingKind::Utf16,
                |_| false,
            )
            .unwrap();
        let err = grant
            .disk
            .as_ref()
            .unwrap()
            .commit_with(&grant.files, &plan, |i| {
                if i == 2 {
                    assert_eq!(fs::read_to_string(&a).unwrap(), "new");
                    assert_eq!(fs::read_to_string(&b).unwrap(), "\u{1f600}x\r\n");
                    return Err(fail("stop after two files"));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err, fail("stop after two files"));
        assert_eq!(fs::read_to_string(&a).unwrap(), "\u{1f600}b\r\n");
        assert!(!b.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "old");
        let mut ui = language();
        ui.set_workspace_files(Some(grant));
        fs::write(&c, "changed").unwrap();
        let mut editors = BTreeMap::new();
        assert!(matches!(
            ui.apply_workspace_edit(&edit, &mut editors, None),
            Err(Error::Stale { .. })
        ));
        assert_eq!(fs::read_to_string(&c).unwrap(), "changed");
        ui.set_workspace_files(Some(WorkspaceFiles::directory(&root, &names).unwrap()));
        ui.apply_workspace_edit(&edit, &mut editors, None).unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "new");
        assert_eq!(fs::read_to_string(&b).unwrap(), "\u{1f600}x\r\n");
        assert!(!c.exists());
        fs::remove_file(a).unwrap();
        fs::remove_file(b).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
