use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use horizon_hidl::Value;

use crate::error::ContentError;
use crate::paths::{file_stem, join_content, parent_dir};
use crate::scripts::{SourceIncludeResolver, read_text_at};
use crate::source::{ContentSource, ContentStore, ListenerId, explain_missing};

pub const DEFAULT_LANGUAGE: &str = "en-gb";
pub const STRINGS_KEY: &str = "strings";
pub const KEY_MARK: char = '@';

/// What a language file says, by key.
type Texts = BTreeMap<String, String>;

/// Called after a language was loaded (see [`Localization::on_changed`]).
pub type ChangedListener = Arc<dyn Fn() + Send + Sync>;

/// The other languages of the loaded folder that were read to answer [`Localization::in_language`],
/// by the cache key of their file. `None` is a file that was read and was no use.
#[derive(Default)]
struct Others(Mutex<HashMap<String, Option<Arc<Texts>>>>);

impl Others {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Option<Arc<Texts>>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Clone for Others {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.map().clone()))
    }
}

impl std::fmt::Debug for Others {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Others")
            .field("read", &self.map().len())
            .finish()
    }
}

/// The subscriptions to [`Localization::on_changed`]. They belong to the texts they were made
/// on: a clone starts with none, and they go when the texts do.
#[derive(Default)]
struct Subscribers {
    next: AtomicU64,
    list: Mutex<Vec<(ListenerId, ChangedListener)>>,
}

impl Subscribers {
    fn list(&self) -> MutexGuard<'_, Vec<(ListenerId, ChangedListener)>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Clone for Subscribers {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for Subscribers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscribers")
            .field("listeners", &self.list().len())
            .finish()
    }
}

/// One loaded language: what [`Localization`] and every [`LocaleSnapshot`] of it share. Never changed once
/// made, a load makes another.
#[derive(Debug, Default)]
struct Catalog {
    language: String,
    folder: String,
    texts: Texts,
}

impl Catalog {
    fn get(&self, key: &str) -> String {
        self.texts
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    /// C# `Localisation.Resolve` without making a string: the text itself, the text by its key, or
    /// the key as written when there is none.
    fn resolve<'a>(&'a self, text: &'a str) -> &'a str {
        let Some(rest) = text.strip_prefix(KEY_MARK) else {
            return text;
        };
        if rest.is_empty() {
            return text;
        }
        if rest.starts_with(KEY_MARK) {
            return rest;
        }
        self.texts.get(rest).map_or(text, String::as_str)
    }

    fn format(&self, key: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
        let text = self.get(key);
        if values.is_empty() || !text.contains('{') {
            return text;
        }
        let mut out = String::with_capacity(text.len() + 16);
        let mut chars = text.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if ch != '{' {
                out.push(ch);
                continue;
            }
            // find closing brace
            if let Some(close_rel) = text[i + ch.len_utf8()..].find('}') {
                let close = i + ch.len_utf8() + close_rel;
                let name = &text[i + ch.len_utf8()..close];
                if let Some((_, v)) = values.iter().find(|(n, _)| *n == name) {
                    use std::fmt::Write as _;
                    let _ = write!(out, "{}", v);
                    // advance chars to close
                    while let Some((j, _)) = chars.peek().copied() {
                        if j <= close {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
            out.push(ch);
        }
        out
    }
}

/// The loaded language as it was when this was taken, for whatever reads texts while another part of the
/// program may load a language (a layout, a paint worker). Taking and cloning one costs a reference count,
/// whatever the language holds, and a later [`Localization::load`] never changes it: it keeps the texts it
/// was taken with until it is dropped.
///
/// [`LocaleSnapshot::generation`] says which load it came from, so a reader keeps the one it has until
/// [`Localization::generation`] is not the same; [`LocaleSnapshot::same_source`] says whether two come from
/// the same loaded language (two catalogs loaded apart can be at the same generation).
#[derive(Debug, Clone)]
pub struct LocaleSnapshot {
    catalog: Arc<Catalog>,
    generation: u64,
}

impl LocaleSnapshot {
    pub fn language(&self) -> &str {
        &self.catalog.language
    }
    pub fn folder(&self) -> &str {
        &self.catalog.folder
    }
    pub fn count(&self) -> usize {
        self.catalog.texts.len()
    }
    pub fn is_empty(&self) -> bool {
        self.catalog.texts.is_empty()
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.catalog.texts.keys()
    }
    pub fn has(&self, key: &str) -> bool {
        self.catalog.texts.contains_key(key)
    }

    /// Which load of its [`Localization`] this came from: 0 before any, one more for each that worked.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether `other` shares this one's loaded language (a clone, or two taken with no load between),
    /// which is when comparing generations says whether they are the same texts.
    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.catalog, &other.catalog)
    }

    /// The text by a key, the key itself if there is none ([`Localization::get`]).
    pub fn get(&self, key: &str) -> String {
        self.catalog.get(key)
    }

    /// [`Localization::format`].
    pub fn format(&self, key: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
        self.catalog.format(key, values)
    }

    /// What a text is to be shown as, without making a string ([`Localization::resolve_text`]).
    pub fn resolve_text<'a>(&'a self, text: &'a str) -> &'a str {
        self.catalog.resolve(text)
    }

    /// [`LocaleSnapshot::resolve_text`] as a `Cow`, which is always borrowed.
    pub fn resolve_cow<'a>(&'a self, text: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(self.catalog.resolve(text))
    }

    pub fn resolve(&self, text: &str) -> String {
        self.catalog.resolve(text).to_owned()
    }
}

/// The loaded language. Cloning it, like taking a [`Localization::snapshot`], is a reference count.
#[derive(Debug, Clone, Default)]
pub struct Localization {
    catalog: Arc<Catalog>,
    generation: u64,
    others: Others,
    changed: Subscribers,
}

impl Localization {
    pub fn new() -> Self {
        Self::default()
    }

    /// Which load this is at: 0 until a language loaded, one more for each load that worked, none for one that failed.
    /// Reading it is a field read, for whatever checks every frame whether the texts it shows are still the ones there are.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The loaded language as it is now, for readers that must not borrow this (see [`LocaleSnapshot`]). O(1).
    pub fn snapshot(&self) -> LocaleSnapshot {
        LocaleSnapshot {
            catalog: Arc::clone(&self.catalog),
            generation: self.generation,
        }
    }

    pub fn language(&self) -> &str {
        &self.catalog.language
    }
    pub fn folder(&self) -> &str {
        &self.catalog.folder
    }
    pub fn count(&self) -> usize {
        self.catalog.texts.len()
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.catalog.texts.keys()
    }
    pub fn has(&self, key: &str) -> bool {
        self.catalog.texts.contains_key(key)
    }

    pub fn get(&self, key: &str) -> String {
        self.catalog.get(key)
    }

    pub fn format(&self, key: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
        self.catalog.format(key, values)
    }

    pub fn is_key(text: &str) -> bool {
        let mut it = text.chars();
        matches!(it.next(), Some('@'))
            && !matches!(it.next(), Some('@'))
            && !text.is_empty()
            && text.len() > 1
    }

    /// What a text is to be shown as. One that starts with an `@` is a key and comes out as the
    /// text by that key (itself, if there is none), anything else is the text itself. Two `@`s
    /// at the start are one `@` written on purpose.
    pub fn resolve(&self, text: &str) -> String {
        self.resolve_cow(text).into_owned()
    }

    /// What a text is to be shown as without making a string: the text itself, the text by its key, or the
    /// key as written when there is none, borrowed from `text` or from the texts. Called every time UI text is
    /// measured and painted.
    pub fn resolve_text<'a>(&'a self, text: &'a str) -> &'a str {
        self.catalog.resolve(text)
    }

    /// [`Localization::resolve_text`] as a `Cow`, which is always borrowed (it never has to allocate).
    pub fn resolve_cow<'a>(&'a self, text: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(self.catalog.resolve(text))
    }

    /// Loads a language out of a folder, which replaces whatever was loaded before. A file with
    /// something wrong with it, or one that is not there, says why and leaves the texts there were.
    /// The error is the text of [`Localization::load`]'s.
    pub fn load_from_source(
        &mut self,
        source: &dyn ContentSource,
        folder: &str,
        language: &str,
    ) -> Result<(), String> {
        self.load(source, folder, language)
            .map_err(|error| match error {
                ContentError::NotFound { path } => {
                    format!("There is no {language} in {folder}, there is no {path}.")
                }
                other => other.to_string(),
            })
    }

    /// [`Localization::load_from_source`] with the kind of failure kept: `NotFound` for a
    /// language that is not in the folder (naming its file), `Pending` for a file, or a file it
    /// includes, that is still being fetched (so the caller can try again later), `Io` for one
    /// that failed to arrive and `InvalidData` for one that is no language. Whatever it is, the
    /// texts that were loaded stay. On success listeners of [`Localization::on_changed`] are told
    /// and the other languages read for [`Localization::in_language`] are forgotten.
    ///
    /// The file is run as HIDL with `include` reading from the same source, a file as it is
    /// written from the root of the source and a nested one next to the file that included it,
    /// the way `Localisation.Read` runs a language in C#.
    pub fn load(
        &mut self,
        source: &dyn ContentSource,
        folder: &str,
        language: &str,
    ) -> Result<(), ContentError> {
        let file = join_content(folder, &format!("{language}.hor"));
        if !source.exists(&file) {
            return Err(explain_missing(
                source,
                &file,
                ContentError::not_found(&file),
            ));
        }
        let texts = read_texts(source, &file)?;
        self.catalog = Arc::new(Catalog {
            language: language.to_owned(),
            folder: folder.to_owned(),
            texts,
        });
        self.generation += 1;
        self.others.map().clear();
        let listeners: Vec<ChangedListener> = self
            .changed
            .list()
            .iter()
            .map(|(_, listener)| listener.clone())
            .collect();
        for listener in listeners {
            listener();
        }
        Ok(())
    }

    /// Has `listener` called whenever a language was loaded, after the texts were replaced (C#
    /// `Localisation.Changed`). A failed load calls nothing. Listeners are called in the order
    /// they were added, on the thread that loaded. They go when this value is dropped (a clone
    /// has none of its own).
    pub fn on_changed(&self, listener: ChangedListener) -> ListenerId {
        let id = ListenerId::from_raw(self.changed.next.fetch_add(1, Ordering::Relaxed) + 1);
        self.changed.list().push((id, listener));
        id
    }

    /// Removes a listener. Returns whether it was there.
    pub fn off_changed(&self, id: ListenerId) -> bool {
        let mut list = self.changed.list();
        let before = list.len();
        list.retain(|(listener, _)| *listener != id);
        list.len() != before
    }

    /// The languages there are in the folder the loaded one came out of, empty with none loaded
    /// (C# `Localisation.Languages`).
    pub fn languages(&self, source: &dyn ContentSource) -> Vec<String> {
        if self.catalog.folder.is_empty() {
            Vec::new()
        } else {
            Self::available(source, &self.catalog.folder)
        }
    }

    /// What a key says in another language of the loaded one's folder, without loading it, `None`
    /// if it has no such key, no such language or the language does not read (C# `Localisation.In`).
    /// The language is read once from the store's installed source and remembered by the cache
    /// key of its file, until the next load. A language that is still being fetched is not
    /// remembered, so asking again later finds it.
    pub fn in_language(&self, store: &ContentStore, language: &str, key: &str) -> Option<String> {
        if language == self.catalog.language {
            return self.catalog.texts.get(key).cloned();
        }
        let file = join_content(&self.catalog.folder, &format!("{language}.hor"));
        let found = store.find(&file);
        let cached = self.others.map().get(&found.key).cloned();
        let read = match cached {
            Some(read) => read,
            None => {
                let source = found.source()?.clone();
                if !source.exists(&file) {
                    return None;
                }
                let read = match read_texts(&*source, &file) {
                    Ok(texts) => Some(Arc::new(texts)),
                    Err(error) if error.is_pending() => return None,
                    Err(_) => None,
                };
                self.others.map().insert(found.key, read.clone());
                read
            }
        };
        read.and_then(|texts| texts.get(key).cloned())
    }

    pub fn available(source: &dyn ContentSource, folder: &str) -> Vec<String> {
        if !source.dir_exists(folder) {
            return Vec::new();
        }
        let mut out: Vec<String> = source
            .enumerate_files(folder, "*.hor", false)
            .into_iter()
            .filter(|p| p.ends_with(".hor"))
            .map(|p| file_stem(&p))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Finds the folder of languages for a file of a game (a layout, say) by looking for a folder
    /// called `localisation` next to it and in the folders above it, `levels` of them, and in the
    /// sibling folders of each (`ui/layouts` next to `ui/localisation`).
    pub fn find_near(source: &dyn ContentSource, path: &str, levels: usize) -> Option<String> {
        let resolved = source.resolve_path(path);
        let mut at = parent_dir(&resolved).map(str::to_owned);
        for _ in 0..=levels {
            let current = at?;
            let here = join_content(&current, "localisation");
            if source.dir_exists(&here) {
                return Some(here);
            }
            for sibling in source.enumerate_dirs(&current) {
                let inside = join_content(&sibling, "localisation");
                if source.dir_exists(&inside) {
                    return Some(inside);
                }
            }
            at = parent_dir(&current).map(str::to_owned);
        }
        None
    }

    /// Reads a file of texts the way a language is read, without loading it as the language
    /// (C# `Localisation.ReadFile`).
    pub fn read_file(
        source: &dyn ContentSource,
        path: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        Self::read_file_checked(source, path).map_err(|error| error.to_string())
    }

    /// [`Localization::read_file`] with the kind of failure kept, as [`Localization::load`] does.
    pub fn read_file_checked(
        source: &dyn ContentSource,
        path: &str,
    ) -> Result<BTreeMap<String, String>, ContentError> {
        read_texts(source, path)
    }
}

/// The texts of the language file at `file`, its includes read from `source`.
fn read_texts(source: &dyn ContentSource, file: &str) -> Result<Texts, ContentError> {
    let text = read_text_at(source, file).map_err(|error| explain_missing(source, file, error))?;
    let mut resolver = SourceIncludeResolver::in_folder(source, "");
    let result = horizon_hidl::run_with_host_and_resolver(
        &text,
        |name, _| Err(format!("{name} is not available while reading texts")),
        |include| resolver.resolve(include),
    );
    let globals = match result {
        Ok(globals) => globals,
        Err(error) => {
            return Err(match resolver.take_blocked() {
                Some(pending) => pending,
                None => ContentError::InvalidData(format!("{file} didn't run, {error}")),
            });
        }
    };
    texts_of(&globals, file).map_err(ContentError::InvalidData)
}

/// Reads a language file's text the way a language is read: the source runs as a HIDL
/// program that declares `strings`, an object of texts. Objects nest (their keys are joined
/// to their parents' with a dot) and a list of texts is one text of lines.
pub fn parse_localization_hor(
    source: &str,
    file: &str,
) -> Result<BTreeMap<String, String>, String> {
    let globals = horizon_hidl::run_with_host(source, |name, _| {
        Err(format!("{name} is not available while reading texts"))
    })
    .map_err(|error| format!("{file} didn't run, {error}"))?;
    texts_of(&globals, file)
}

/// The `strings` a language file declared, as texts by key.
fn texts_of(globals: &[(String, Value)], file: &str) -> Result<Texts, String> {
    let strings = globals
        .iter()
        .find(|(name, _)| name == STRINGS_KEY)
        .and_then(|(_, value)| value.as_object())
        .ok_or_else(|| format!("{file} has to declare an object called {STRINGS_KEY}."))?;
    let mut texts = BTreeMap::new();
    flatten(strings, "", &mut texts, file)?;
    Ok(texts)
}

fn flatten(
    values: &[(String, Value)],
    prefix: &str,
    into: &mut BTreeMap<String, String>,
    file: &str,
) -> Result<(), String> {
    for (name, value) in values {
        let key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        match value {
            Value::String(text) => {
                into.insert(key, text.clone());
            }
            Value::Object(inside) => flatten(inside, &key, into, file)?,
            // A long text a line to a text of the list, the lines joined.
            Value::Array(lines) => {
                let mut joined = String::new();
                for (i, line) in lines.iter().enumerate() {
                    let Value::String(line) = line else {
                        return Err(format!("{file} has a line of {key} that isn't a text."));
                    };
                    if i > 0 {
                        joined.push('\n');
                    }
                    joined.push_str(line);
                }
                into.insert(key, joined);
            }
            _ => {
                return Err(format!(
                    "{file} has {key} as something that isn't a text, a list of lines of one, or an object of them."
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemorySource;

    const EN: &str = r#"let strings = {
        main_menu: { quit: "Quit", welcome: "Hello {name}" },
        help: ["one", "two"]
    };"#;

    fn package() -> MemorySource {
        MemorySource::from_embedded(&[
            ("Assets/ui/localisation/en-gb.hor", EN.as_bytes()),
            ("Assets/ui/localisation/fr.hor", EN.as_bytes()),
            ("Assets/ui/layouts/menu.hor", b"".as_slice()),
        ])
        .unwrap()
    }

    #[test]
    fn loads_nested_and_joined_texts() {
        let mut texts = Localization::new();
        texts
            .load_from_source(&package(), "Assets/ui/localisation", "en-gb")
            .unwrap();
        assert_eq!(texts.get("main_menu.quit"), "Quit");
        assert_eq!(texts.get("help"), "one\ntwo");
        assert_eq!(
            texts.format("main_menu.welcome", &[("name", &"Ryu")]),
            "Hello Ryu"
        );
        assert_eq!(texts.resolve("@main_menu.quit"), "Quit");
        assert_eq!(texts.resolve("@@literal"), "@literal");
        assert_eq!(texts.resolve("@missing"), "@missing");
    }

    #[test]
    fn lists_languages_and_finds_the_folder_next_to_a_layout() {
        let source = package();
        assert_eq!(
            Localization::available(&source, "Assets/ui/localisation"),
            ["en-gb", "fr"]
        );
        assert_eq!(
            Localization::find_near(&source, "Assets/ui/layouts/menu.hor", 4).as_deref(),
            Some("Assets/ui/localisation")
        );
    }

    #[test]
    fn reports_files_that_are_not_texts() {
        assert!(parse_localization_hor("let other = {};", "x.hor").is_err());
        assert!(parse_localization_hor("let strings = { a: 1 };", "x.hor").is_err());
    }
}
