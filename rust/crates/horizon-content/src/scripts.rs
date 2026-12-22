//! HIDL scripts read through the content store.
//!
//! A script's `include("file.hor")` resolves against the folder of the script that was run and
//! reads the file from the same installed source. An include that is still being fetched, one
//! that failed and one that does not exist are told apart, and the files read are returned so
//! callers can reload the script when one of them changes.

use horizon_hidl::Value;

use crate::error::ContentError;
use crate::paths::{join_content, parent_of};
use crate::source::{
    ContentSource, ContentStore, FoundContent, ReadAll, decode_text, explain_missing,
};

/// A script that ran.
#[derive(Debug, Clone)]
pub struct ScriptRun {
    /// The canonical path of the script.
    pub path: String,
    /// The script's top-level variables in declaration order.
    pub globals: Vec<(String, Value)>,
    /// The canonical paths of the files it included, in the order they were first read.
    pub includes: Vec<String>,
}

impl ScriptRun {
    pub fn global(&self, name: &str) -> Option<&Value> {
        self.globals
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// Every file the result depends on: the script and what it included.
    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.path.as_str()).chain(self.includes.iter().map(String::as_str))
    }
}

/// The text of a file read from `source` by its canonical path, told apart from the ways it can
/// fail (`NotFound`, `Pending`, `Io`).
pub(crate) fn read_text_at(
    source: &dyn ContentSource,
    resolved: &str,
) -> Result<String, ContentError> {
    let bytes = source
        .read_bytes(resolved)
        .map_err(|error| ContentError::from_io(resolved, &error))?;
    decode_text(bytes).map_err(|error| ContentError::io(resolved, error.to_string()))
}

/// Reads the bytes of a found file as text, the way script files are read.
pub(crate) fn read_script_text(found: &FoundContent) -> Result<String, ContentError> {
    let bytes = found
        .read_bytes()
        .map_err(|error| ContentError::from_io(&found.path, &error))?;
    decode_text(bytes).map_err(|error| ContentError::io(&found.path, error.to_string()))
}

/// What both resolvers keep: the folder includes are read from, the files read so far in the
/// order they were first read, and the first include that was still on its way.
#[derive(Debug, Default)]
struct Includes {
    base: String,
    includes: Vec<String>,
    blocked: Option<ContentError>,
}

impl Includes {
    fn new(base: &str) -> Self {
        Self {
            base: base.to_owned(),
            ..Self::default()
        }
    }

    fn resolve(&mut self, source: &dyn ContentSource, include: &str) -> Result<String, String> {
        let joined = join_content(&self.base, include);
        let resolved = source.resolve_path(&joined);
        match read_text_at(source, &resolved) {
            Ok(text) => {
                if !self.includes.contains(&resolved) {
                    self.includes.push(resolved);
                }
                Ok(text)
            }
            Err(error) => {
                let error = explain_missing(source, &joined, error);
                let message = format!("include '{include}': {error}");
                if error.is_pending() {
                    self.blocked.get_or_insert(error);
                }
                Err(message)
            }
        }
    }
}

/// Reads the includes of a script from the installed source of a [`ContentStore`], each one next
/// to the script that was run (a nested include next to the file that included it).
pub struct IncludeResolver<'a> {
    store: &'a ContentStore,
    state: Includes,
}

impl<'a> IncludeResolver<'a> {
    pub fn new(store: &'a ContentStore, script_path: &str) -> Self {
        Self {
            store,
            state: Includes::new(parent_of(script_path)),
        }
    }

    pub fn resolve(&mut self, include: &str) -> Result<String, String> {
        let source = self.store.source();
        self.state.resolve(&*source, include)
    }

    pub fn includes(&self) -> &[String] {
        &self.state.includes
    }

    pub fn take_blocked(&mut self) -> Option<ContentError> {
        self.state.blocked.take()
    }

    pub fn into_includes(self) -> Vec<String> {
        self.state.includes
    }
}

/// [`IncludeResolver`] over a source on its own, for what is read without a store: a language
/// file, say. Includes are read from `base` (the folder of the script, or empty for the root of
/// the source, which is where HIDL looks for the includes of a program that is not a file).
pub struct SourceIncludeResolver<'a> {
    source: &'a dyn ContentSource,
    state: Includes,
}

impl<'a> SourceIncludeResolver<'a> {
    /// Includes next to the script at `script_path`.
    pub fn new(source: &'a dyn ContentSource, script_path: &str) -> Self {
        Self::in_folder(source, parent_of(script_path))
    }

    /// Includes read from `folder`, `""` being the root of the source.
    pub fn in_folder(source: &'a dyn ContentSource, folder: &str) -> Self {
        Self {
            source,
            state: Includes::new(folder),
        }
    }

    pub fn resolve(&mut self, include: &str) -> Result<String, String> {
        self.state.resolve(self.source, include)
    }

    pub fn includes(&self) -> &[String] {
        &self.state.includes
    }

    /// The first include that was still on its way when the script asked for it, once.
    pub fn take_blocked(&mut self) -> Option<ContentError> {
        self.state.blocked.take()
    }

    pub fn into_includes(self) -> Vec<String> {
        self.state.includes
    }
}

/// Runs the script at `path`. Host calls (`name(args)` the script makes that are not built in)
/// go to `host`.
///
/// Failure paths:
/// * the script itself is missing, failed to arrive or is still arriving: that error as is
///   (`ContentError::Pending` for the last, so the caller can retry later);
/// * an include is still arriving: `ContentError::Pending` naming the include;
/// * an include failed to arrive or is missing, or the script is wrong: `InvalidData` naming
///   the script, the include and the reason.
pub fn run_script<F>(store: &ContentStore, path: &str, host: F) -> Result<ScriptRun, ContentError>
where
    F: FnMut(&str, &[Value]) -> Result<Value, String>,
{
    let found = store.find(path);
    let source = read_script_text(&found).map_err(|error| store.explain_missing(path, error))?;
    let mut resolver = IncludeResolver::new(store, &found.path);
    let result = horizon_hidl::run_with_host_and_resolver(&source, host, |include| {
        resolver.resolve(include)
    });
    match result {
        Ok(globals) => Ok(ScriptRun {
            path: found.path,
            globals,
            includes: resolver.into_includes(),
        }),
        Err(error) => match resolver.take_blocked() {
            Some(pending) => Err(pending),
            None => Err(ContentError::InvalidData(format!(
                "{}: {error}",
                found.path
            ))),
        },
    }
}
