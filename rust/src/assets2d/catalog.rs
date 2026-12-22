//! A project's list of scenes: `scenes.hor`, the C# `GameSceneCatalog`.
//!
//! ```text
//! let scenes = [
//!   { "id": "practice-japan", "title": "Practice in Japan", "description": "Blocky against a dummy.",
//!     "kind": "fight", "scene": "Assets/scenes/practice-japan.scene.hor" }
//! ];
//! ```
//!
//! `id` and `title` are required; ids use lowercase letters, digits and hyphens and are unique.
//! The file is read through a [`ContentStore`], so it comes from a folder, a package or a browser
//! fetch alike. The game picks a scene with [`GameSceneCatalog::try_resolve_requested`], which
//! honours `HORIZON_GAME_SCENE` the way the C# engine does.

use std::fmt;

use horizon_content::paths::join_content;
use horizon_content::{ContentError, ContentStore, LoadState, run_script};
use horizon_hidl::Value;

/// Why a catalog could not be read.
#[derive(Debug, Clone)]
pub enum CatalogError {
    /// The file could not be read: failed, or still arriving ([`CatalogError::is_pending`]).
    Content(ContentError),
    /// The file was read and is not a valid catalog. The message names the file and the fault.
    Invalid(String),
}

impl CatalogError {
    /// Whether the catalog file is still being fetched, so asking again later may work.
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Content(e) if e.is_pending())
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(e) => e.fmt(f),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<ContentError> for CatalogError {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

/// One entry of `scenes.hor`: an id the editor and the game agree on, what to call it, and
/// whatever else the game wants to know to start it. Fields the engine does not know are kept
/// for the game to read with [`try_get_string`](Self::try_get_string) and the others.
#[derive(Debug, Clone, PartialEq)]
pub struct GameSceneEntry {
    id: String,
    title: String,
    description: Option<String>,
    kind: Option<String>,
    data: Vec<(String, Value)>,
}

impl GameSceneEntry {
    /// Lowercase letters, digits and hyphens. What `HORIZON_GAME_SCENE` names.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What a scene picker shows.
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The kind of scene, up to the game, if given.
    pub fn kind(&self) -> Option<&str> {
        self.kind.as_deref()
    }

    /// Every field of the entry by name, the standard ones included, in file order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.data.iter().map(|(k, _)| k.as_str())
    }

    /// Every field with its value, in file order.
    pub fn fields(&self) -> &[(String, Value)] {
        &self.data
    }

    pub fn has(&self, key: &str) -> bool {
        self.value(key).is_some()
    }

    /// A field as it was written.
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.data.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// A text field, `None` when it is missing or is not text.
    pub fn try_get_string(&self, key: &str) -> Option<&str> {
        self.value(key).and_then(Value::as_str)
    }

    /// A text field, or `fallback` when it is missing or is not text.
    pub fn get_string<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.try_get_string(key).unwrap_or(fallback)
    }

    pub fn try_get_number(&self, key: &str) -> Option<f64> {
        self.value(key).and_then(Value::as_f64)
    }

    pub fn try_get_bool(&self, key: &str) -> Option<bool> {
        self.value(key).and_then(Value::as_bool)
    }

    /// A list of texts, `None` when it is missing or holds anything but text.
    pub fn try_get_strings(&self, key: &str) -> Option<Vec<&str>> {
        self.value(key)?
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect()
    }
}

impl fmt::Display for GameSceneEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.id, self.title)
    }
}

/// A project's list of scenes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameSceneCatalog {
    scenes: Vec<GameSceneEntry>,
    source: Option<String>,
}

impl GameSceneCatalog {
    /// The catalog's file name, beside the project.
    pub const FILE_NAME: &'static str = "scenes.hor";

    /// The variable the editor sets to the id of the scene to play.
    pub const ENVIRONMENT_VARIABLE: &'static str = "HORIZON_GAME_SCENE";

    /// An empty catalog, for a project without a `scenes.hor`.
    pub fn empty() -> Self {
        Self::default()
    }

    /// The file the catalog was read from, `None` when it was parsed from text.
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// Every scene in the order of the file.
    pub fn scenes(&self) -> &[GameSceneEntry] {
        &self.scenes
    }

    pub fn is_empty(&self) -> bool {
        self.scenes.is_empty()
    }

    /// Reads `scenes.hor` text. `source` names the file in errors (`scenes.hor` when `None`).
    /// The text cannot `include` other files; [`load`](Self::load) can.
    pub fn parse(text: &str, source: Option<&str>) -> Result<Self, CatalogError> {
        let place = source.unwrap_or(Self::FILE_NAME);
        let globals = horizon_hidl::run_with_host_and_resolver(
            text,
            |call, _| Err(format!("`{call}` is not available in a scene catalog")),
            |include| Err(format!("cannot include '{include}' when parsing text")),
        )
        .map_err(|e| CatalogError::Invalid(format!("{place}: {e}")))?;
        let scenes = globals.iter().find(|(k, _)| k == "scenes").map(|(_, v)| v);
        Self::from_value(scenes, place, source)
    }

    fn from_value(
        scenes: Option<&Value>,
        place: &str,
        source: Option<&str>,
    ) -> Result<Self, CatalogError> {
        let invalid = |message: String| CatalogError::Invalid(format!("{place}: {message}"));
        let Some(items) = scenes.and_then(Value::as_array) else {
            return Err(invalid(
                "expected `let scenes = [ ... ];`, a list of scenes.".to_owned(),
            ));
        };
        let mut list: Vec<GameSceneEntry> = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let Some(object) = item.as_object() else {
                return Err(invalid(format!("scene {index} isn't an object.")));
            };
            let field = |key: &str| object.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            let id = required_text(field("id"))
                .ok_or_else(|| invalid(format!("scene {index} needs a `id` that is text.")))?;
            if !Self::is_valid_id(id) {
                return Err(invalid(format!(
                    "scene id '{id}' may only use lowercase letters, digits and hyphens."
                )));
            }
            if list.iter().any(|s| s.id == id) {
                return Err(invalid(format!("scene id '{id}' is there twice.")));
            }
            let title = required_text(field("title"))
                .ok_or_else(|| invalid(format!("scene {index} needs a `title` that is text.")))?;
            let optional = |key: &str| -> Result<Option<String>, CatalogError> {
                match field(key) {
                    None => Ok(None),
                    Some(value) => required_text(Some(value))
                        .map(|t| Some(t.to_owned()))
                        .ok_or_else(|| invalid(format!("`{key}` of scene '{id}' should be text."))),
                }
            };
            list.push(GameSceneEntry {
                id: id.to_owned(),
                title: title.to_owned(),
                description: optional("description")?,
                kind: optional("kind")?,
                data: object.to_vec(),
            });
        }
        Ok(Self {
            scenes: list,
            source: source.map(str::to_owned),
        })
    }

    /// Reads a `scenes.hor` through `store`, `include`s resolved from the same source. The
    /// catalog's [`source`](Self::source) is the file's canonical content path. A file that is
    /// still being fetched is an error with [`CatalogError::is_pending`].
    pub fn load(store: &ContentStore, path: &str) -> Result<Self, CatalogError> {
        let run = run_script(store, path, |call, _| {
            Err(format!("`{call}` is not available in a scene catalog"))
        })?;
        Self::from_value(run.global("scenes"), &run.path, Some(&run.path))
    }

    /// Reads the `scenes.hor` in `directory` (a content path, empty for the root). A file that
    /// is not there is an [`empty`](Self::empty) catalog and no error; a broken one is an error.
    pub fn try_load_from(store: &ContentStore, directory: &str) -> Result<Self, CatalogError> {
        let path = join_content(directory, Self::FILE_NAME);
        let found = store.find(&path);
        if !found.exists() && matches!(store.load_state(&found.path), LoadState::Missing) {
            return Ok(Self::empty());
        }
        Self::load(store, &path)
    }

    /// The scene with `id`.
    pub fn find(&self, id: &str) -> Option<&GameSceneEntry> {
        self.scenes.iter().find(|s| s.id == id)
    }

    /// Whether `id` is a valid scene id: lowercase letters, digits and hyphens, at least one.
    pub fn is_valid_id(id: &str) -> bool {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }

    /// The id the editor asked for in [`ENVIRONMENT_VARIABLE`](Self::ENVIRONMENT_VARIABLE),
    /// `None` when it is unset or blank. `environment` looks a variable up: `|k| std::env::var(k).ok()`
    /// on a desktop, anything at all in a browser or a test.
    pub fn requested_id(environment: impl Fn(&str) -> Option<String>) -> Option<String> {
        environment(Self::ENVIRONMENT_VARIABLE)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    /// [`requested_id`](Self::requested_id) from the process environment (no variables exist on
    /// `wasm32`, so it is `None` there).
    pub fn requested_id_from_process() -> Option<String> {
        Self::requested_id(|key| std::env::var(key).ok())
    }

    /// The scene `id` names, or the editor's request when `id` is `None`. `Ok(None)` when nothing
    /// was asked for; an error saying why when what was asked for is not a scene of this catalog.
    pub fn try_resolve_requested(
        &self,
        id: Option<&str>,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<&GameSceneEntry>, String> {
        let requested = Self::requested_id(environment);
        let Some(wanted) = id.or(requested.as_deref()) else {
            return Ok(None);
        };
        if !Self::is_valid_id(wanted) {
            return Err(format!(
                "'{wanted}' isn't a scene id, they use lowercase letters, digits and hyphens."
            ));
        }
        match self.find(wanted) {
            Some(entry) => Ok(Some(entry)),
            None => {
                let known = if self.scenes.is_empty() {
                    "there are none".to_owned()
                } else {
                    self.scenes
                        .iter()
                        .map(|s| s.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                Err(format!(
                    "There is no scene '{wanted}' in {} ({known}).",
                    self.source.as_deref().unwrap_or(Self::FILE_NAME)
                ))
            }
        }
    }
}

/// Text that is not blank and has no control characters.
fn required_text(value: Option<&Value>) -> Option<&str> {
    let text = value?.as_str()?;
    (!text.trim().is_empty() && !text.chars().any(char::is_control)).then_some(text)
}
