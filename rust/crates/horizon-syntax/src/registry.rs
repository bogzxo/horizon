//! Language resolution and grammar lookup, the Rust side of C# `CodeLanguages`, `CodeLanguages.Files` and
//! `CodeLanguages.Mending`.
//!
//! The registry knows the grammars VS Code ships (packaged under `grammars/vscode`, see `grammars/NOTICE.md`), the
//! three grammars Horizon owns (D, TOML and HIDL) and any grammar a caller registers. A language is found by its id, by
//! a manual override, by a `files.associations` glob, by file name, by extension or by a `#!` line. A grammar is found
//! by its scope name, and a highlighter that is built from it resolves the includes and injections of other grammars
//! through the same registry.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::bundled::PACKAGES;
use crate::json::{JsonValue, parse_json_value};
use crate::textmate::{
    D_TMLANGUAGE_JSON, GrammarError, GrammarRule, HIDL_TMLANGUAGE_JSON, TOML_TMLANGUAGE_JSON,
    TextMateGrammar, TextMateHighlighter,
};
use crate::tm_engine::{Engine, GrammarSource};
use crate::{Highlighter, Language};

pub const PLAIN_TEXT: &str = "plaintext";

/// A language the registry can highlight: its id, display name, grammar scope and the extensions that select it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLanguage {
    pub name: String,
    pub id: String,
    pub scope: String,
    pub extensions: Vec<String>,
}

#[derive(Clone, Debug)]
struct Association {
    glob: String,
    language_id: String,
    patterns: Vec<String>,
    on_path: bool,
    specificity: u8,
}

/// The outcome of resolving a file or an id: the language id, and the grammar scope when a grammar is there for it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hit {
    id: String,
    scope: Option<String>,
}

/* ------------------------------------------------------------------ catalog of the packaged grammars */

/// One language of a grammar package's `contributes.languages`.
#[derive(Debug)]
struct LanguageInfo {
    id: String,
    name: String,
    aliases: Vec<String>,
    /// Extensions with their dot, in lower case.
    extensions: Vec<String>,
    /// Exact file names, in lower case.
    filenames: Vec<String>,
    /// The scope of the grammar the package gives this language.
    scope: Option<String>,
}

/// What the `package.json` files of the packaged grammars say, read once.
#[derive(Debug, Default)]
struct Catalog {
    languages: Vec<LanguageInfo>,
    by_id: HashMap<String, usize>,
    by_alias: HashMap<String, usize>,
    by_extension: HashMap<String, usize>,
    by_filename: HashMap<String, usize>,
    /// Scope name to the package and file index in `PACKAGES`.
    grammars: HashMap<String, (usize, usize)>,
    /// `injectTo` target scope to the scopes of the grammars that inject into it.
    injectors: HashMap<String, Vec<String>>,
    /// Scope name to the language that is named after it, or else the first one that has it.
    scope_language: HashMap<String, usize>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(build_catalog)
}

fn build_catalog() -> Catalog {
    let mut catalog = Catalog::default();
    for (package_index, package) in PACKAGES.iter().enumerate() {
        let Ok(root) = parse_json_value(package.package_json) else {
            continue;
        };
        let Some(contributes) = root.get("contributes") else {
            continue;
        };

        let mut language_scopes: HashMap<String, String> = HashMap::new();
        for grammar in contributes
            .get("grammars")
            .and_then(JsonValue::as_array)
            .unwrap_or(&[])
        {
            let (Some(scope), Some(path)) = (
                grammar.get("scopeName").and_then(JsonValue::as_str),
                grammar.get("path").and_then(JsonValue::as_str),
            ) else {
                continue;
            };
            let Some(file_index) = package.files.iter().position(|f| f.path == path) else {
                continue;
            };
            catalog
                .grammars
                .entry(scope.to_owned())
                .or_insert((package_index, file_index));
            if let Some(targets) = grammar.get("injectTo") {
                for target in targets.strings() {
                    let list = catalog.injectors.entry(target).or_default();
                    if !list.iter().any(|s| s == scope) {
                        list.push(scope.to_owned());
                    }
                }
            }
            if let Some(language) = grammar.get("language").and_then(JsonValue::as_str) {
                language_scopes
                    .entry(language.to_owned())
                    .or_insert_with(|| scope.to_owned());
            }
        }

        for language in contributes
            .get("languages")
            .and_then(JsonValue::as_array)
            .unwrap_or(&[])
        {
            let Some(id) = language.get("id").and_then(JsonValue::as_str) else {
                continue;
            };
            let aliases = language
                .get("aliases")
                .map(JsonValue::strings)
                .unwrap_or_default();
            let extensions: Vec<String> = language
                .get("extensions")
                .map(JsonValue::strings)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.starts_with('.') && !e.contains('*'))
                .map(|e| e.to_ascii_lowercase())
                .collect();
            let filenames: Vec<String> = language
                .get("filenames")
                .map(JsonValue::strings)
                .unwrap_or_default()
                .into_iter()
                .filter(|f| !f.contains('*'))
                .map(|f| f.to_ascii_lowercase())
                .collect();
            let scope = language_scopes.get(id).cloned();

            if let Some(&existing) = catalog.by_id.get(&id.to_ascii_lowercase()) {
                // The same language id in a second package (Git's `diff` next to the diff package's):
                // keep the first grammar and take any extension the first one lacks.
                let info = &mut catalog.languages[existing];
                for e in extensions {
                    if !info.extensions.contains(&e) {
                        info.extensions.push(e);
                    }
                }
                for f in filenames {
                    if !info.filenames.contains(&f) {
                        info.filenames.push(f);
                    }
                }
                for a in aliases {
                    if !info.aliases.contains(&a) {
                        info.aliases.push(a);
                    }
                }
                if info.scope.is_none() {
                    info.scope = scope;
                }
                continue;
            }
            let name = aliases.first().cloned().unwrap_or_else(|| id.to_owned());
            catalog
                .by_id
                .insert(id.to_ascii_lowercase(), catalog.languages.len());
            catalog.languages.push(LanguageInfo {
                id: id.to_owned(),
                name,
                aliases,
                extensions,
                filenames,
                scope,
            });
        }
    }

    // Lookups by alias, extension and file name only see the languages that have a grammar, and the first one to
    // claim an extension keeps it, as in the C# grammar package's own extension lookup.
    for (index, info) in catalog.languages.iter().enumerate() {
        for alias in &info.aliases {
            catalog
                .by_alias
                .entry(alias.to_ascii_lowercase())
                .or_insert(index);
        }
        if info.scope.is_none() {
            continue;
        }
        for ext in &info.extensions {
            catalog.by_extension.entry(ext.clone()).or_insert(index);
        }
        for name in &info.filenames {
            catalog.by_filename.entry(name.clone()).or_insert(index);
        }
    }
    let mut scope_candidates: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, info) in catalog.languages.iter().enumerate() {
        if let Some(scope) = &info.scope {
            scope_candidates.entry(scope).or_default().push(index);
        }
    }
    let mut scope_language = HashMap::new();
    for (scope, candidates) in scope_candidates {
        let named_after = candidates.iter().copied().find(|&i| {
            let id = &catalog.languages[i].id;
            scope.rsplit('.').next().is_some_and(|last| last == id)
        });
        if let Some(index) = named_after.or_else(|| candidates.first().copied()) {
            scope_language.insert(scope.to_owned(), index);
        }
    }
    catalog.scope_language = scope_language;
    catalog
}

/// The grammars Horizon ships itself, by scope.
fn builtin_json(scope: &str) -> Option<&'static str> {
    match scope {
        "source.d" => Some(D_TMLANGUAGE_JSON),
        "source.toml" => Some(TOML_TMLANGUAGE_JSON),
        "source.hidl" => Some(HIDL_TMLANGUAGE_JSON),
        _ => None,
    }
}

/// The parsed packaged grammar of `scope`, parsed on first use and shared by every registry.
fn packaged_grammar(scope: &str) -> Option<Arc<TextMateGrammar>> {
    static PARSED: OnceLock<Mutex<HashMap<String, Option<Arc<TextMateGrammar>>>>> = OnceLock::new();
    let cache = PARSED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = lock(cache).get(scope) {
        return found.clone();
    }
    let json = match builtin_json(scope) {
        Some(json) => json,
        None => {
            let &(package, file) = catalog().grammars.get(scope)?;
            PACKAGES[package].files[file].json
        }
    };
    let parsed = TextMateGrammar::from_json(json).ok().map(|mut grammar| {
        if grammar.scope_name == "text.xml" {
            mend_xml_comments(&mut grammar);
        }
        Arc::new(grammar)
    });
    lock(cache).insert(scope.to_owned(), parsed.clone());
    parsed
}

/// C# `CodeLanguages.Mending`: the XML grammar's `<!--` and `<%--` comment rules carry no name of their own, so a
/// comment's text would not be a comment. Name them `comment.block.xml`.
fn mend_xml_comments(grammar: &mut TextMateGrammar) {
    fn mend(rule: &mut GrammarRule) {
        if rule.scope.is_none() && matches!(rule.begin_pattern.as_deref(), Some("<!--" | "<%--")) {
            rule.scope = Some("comment.block.xml".to_owned());
        }
        for child in &mut rule.patterns {
            mend(child);
        }
    }
    if let Some(rules) = grammar.repository.get_mut("comments") {
        for rule in rules {
            mend(rule);
        }
    }
}

type Engines = Arc<Mutex<HashMap<String, Arc<Engine>>>>;

fn packaged_engines() -> Engines {
    static ENGINES: OnceLock<Engines> = OnceLock::new();
    Arc::clone(ENGINES.get_or_init(Default::default))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/* ------------------------------------------------------------------ the registry */

/// Asset-driven language registry mirroring C# `CodeLanguages` + `CodeLanguages.Files`.
///
/// Resolves languages by manual per-file override, glob associations (`files.associations`), exact file names
/// (`Dockerfile`, `Makefile`, `.gitignore`, `.env.*`), backup-suffix-stripped names (`a.cs.orig`, `m.go.REMOTE_1234`),
/// extensions, and `#!` interpreters. Grammars are the packaged VS Code ones, Horizon's own D, TOML and HIDL ones and
/// the ones registered with [`Self::register_tmlanguage_json`]; they are parsed and compiled when a highlighter asks.
#[derive(Clone, Debug)]
pub struct LanguageRegistry {
    overrides: HashMap<String, String>,
    associations: Vec<Association>,
    /// Extensions callers registered, to a scope name.
    custom_extensions: HashMap<String, String>,
    /// Grammars callers registered. They win over the packaged ones of the same scope.
    custom_grammars: HashMap<String, Arc<TextMateGrammar>>,
    /// Compiled engines by root scope. Those of the packaged grammars are one set for the whole program, a registry
    /// that has a grammar of its own keeps its own.
    engines: Engines,
    version: u64,
}

impl Default for LanguageRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl GrammarSource for LanguageRegistry {
    fn grammar(&self, scope: &str) -> Option<Arc<TextMateGrammar>> {
        self.custom_grammars
            .get(scope)
            .cloned()
            .or_else(|| packaged_grammar(scope))
    }

    fn injectors(&self, target: &str) -> Vec<String> {
        catalog().injectors.get(target).cloned().unwrap_or_default()
    }
}

impl LanguageRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            overrides: HashMap::new(),
            associations: Vec::new(),
            custom_extensions: HashMap::new(),
            custom_grammars: HashMap::new(),
            engines: packaged_engines(),
            version: 0,
        }
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Registers a file extension (e.g. `".hor"`) to a TextMate scope (e.g. `"source.hidl"`).
    pub fn register_extension(
        &mut self,
        extension: impl Into<String>,
        scope_name: impl Into<String>,
    ) {
        let mut ext = extension.into().to_ascii_lowercase();
        if !ext.starts_with('.') {
            ext.insert(0, '.');
        }
        self.custom_extensions.insert(ext, scope_name.into());
        self.version = self.version.wrapping_add(1);
    }

    /// Parses and registers a `.tmLanguage.json` grammar asset, associating its `fileTypes`. A grammar with the scope
    /// of a packaged one replaces it for this registry.
    pub fn register_tmlanguage_json(&mut self, json: &str) -> Result<String, GrammarError> {
        let grammar = TextMateGrammar::from_json(json)?;
        let scope = grammar.scope_name.clone();
        for ext in &grammar.file_types {
            let normalized = if ext.starts_with('.') {
                ext.to_ascii_lowercase()
            } else {
                format!(".{}", ext.to_ascii_lowercase())
            };
            self.custom_extensions
                .entry(normalized)
                .or_insert_with(|| scope.clone());
        }
        self.custom_grammars
            .insert(scope.clone(), Arc::new(grammar));
        // Engines that included the replaced grammar are stale: start a cache of this registry's own.
        self.engines = Arc::new(Mutex::new(HashMap::new()));
        self.version = self.version.wrapping_add(1);
        Ok(scope)
    }

    /// Sets manual per-path language override (`PLAIN_TEXT` disables highlighting).
    pub fn set_override(&mut self, path: &str, language_id: Option<&str>) {
        let key = normalize_path_key(path);
        match language_id {
            Some(id) => {
                self.overrides.insert(key, id.to_owned());
            }
            None => {
                self.overrides.remove(&key);
            }
        }
        self.version = self.version.wrapping_add(1);
    }

    /// The language a file was set to by hand, as it was given to [`Self::set_override`] (`PLAIN_TEXT` for uncoloured),
    /// `None` when its language is worked out. C# `OverrideOf`. The path is matched the way `set_override` keeps it, with
    /// no regard to case or to which way its slashes lean, so an editor's language picker can show what is set for the
    /// file it has open.
    #[must_use]
    pub fn override_of(&self, path: &str) -> Option<&str> {
        self.overrides
            .get(&normalize_path_key(path))
            .map(String::as_str)
    }

    /// Replaces `files.associations` globs (sorted most-specific first).
    pub fn set_associations<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (String, String)>,
    {
        let mut built = Vec::new();
        for (glob, lang) in entries {
            let trimmed = glob.trim().replace('\\', "/");
            if trimmed.is_empty() || lang.is_empty() {
                continue;
            }
            let specificity = glob_specificity(&trimmed);
            let patterns = expand_braces(&trimmed);
            let on_path = trimmed.contains('/');
            built.push(Association {
                glob: trimmed,
                language_id: lang,
                patterns,
                on_path,
                specificity,
            });
        }
        built.sort_by(|a, b| {
            b.specificity
                .cmp(&a.specificity)
                .then_with(|| b.glob.len().cmp(&a.glob.len()))
        });
        self.associations = built;
        self.version = self.version.wrapping_add(1);
    }

    /* -------------------------------------------------------------- grammars */

    /// Whether a grammar with this scope name is known.
    #[must_use]
    pub fn has_grammar(&self, scope: &str) -> bool {
        self.custom_grammars.contains_key(scope)
            || builtin_json(scope).is_some()
            || catalog().grammars.contains_key(scope)
    }

    /// Every grammar scope the registry can build a highlighter for, sorted.
    #[must_use]
    pub fn grammar_scopes(&self) -> Vec<String> {
        let mut scopes: Vec<String> = catalog().grammars.keys().cloned().collect();
        for scope in ["source.d", "source.toml", "source.hidl"] {
            scopes.push(scope.to_owned());
        }
        scopes.extend(self.custom_grammars.keys().cloned());
        scopes.sort();
        scopes.dedup();
        scopes
    }

    /// The parsed grammar for `scope` (registered, Horizon's own or packaged), parsed on first use.
    #[must_use]
    pub fn registered_grammar(&self, scope: &str) -> Option<Arc<TextMateGrammar>> {
        self.grammar(scope)
    }

    /// The compiled engine of a root scope, built once and shared by every highlighter of it.
    fn engine(&self, scope: &str) -> Option<Arc<Engine>> {
        if let Some(found) = lock(&self.engines).get(scope) {
            return Some(Arc::clone(found));
        }
        // Built outside the lock: building parses every grammar the root includes.
        let built = Arc::new(TextMateHighlighter::build_engine(scope, self)?);
        let mut engines = lock(&self.engines);
        Some(Arc::clone(engines.entry(scope.to_owned()).or_insert(built)))
    }

    /// Returns a [`TextMateHighlighter`] for the grammar with this scope name, includes and injections resolved.
    #[must_use]
    pub fn textmate_for_scope(&self, scope: &str) -> Option<TextMateHighlighter> {
        self.engine(scope).map(|engine| {
            TextMateHighlighter::from_engine(engine)
                .with_builtin_hidl(
                    scope == "source.hidl" && !self.custom_grammars.contains_key(scope),
                )
                .with_fenced_hidl(scope == "text.html.markdown")
        })
    }

    /// Returns a [`TextMateHighlighter`] for the grammar of the language `path` resolves to.
    #[must_use]
    pub fn textmate_for_file(
        &self,
        path: &str,
        first_line: Option<&str>,
    ) -> Option<TextMateHighlighter> {
        let scope = self.scope_for_file(path, first_line)?;
        self.textmate_for_scope(&scope)
    }

    /// Returns a [`TextMateHighlighter`] for a [`Language`] of the closed set, when a grammar exists for it.
    #[must_use]
    pub fn textmate_for_language(&self, language: Language) -> Option<TextMateHighlighter> {
        self.textmate_for_scope(language.textmate_scope())
    }

    /// Returns a [`TextMateHighlighter`] for a language id or alias (`csharp`, `C#`, `rust`, `toml`).
    #[must_use]
    pub fn textmate_for_language_id(&self, id: &str) -> Option<TextMateHighlighter> {
        let scope = self.lookup_language(id)?.scope?;
        self.textmate_for_scope(&scope)
    }

    /* -------------------------------------------------------------- languages */

    /// The language ids the registry lists, ordered by name: every packaged language that has a grammar and
    /// extensions, plus D, Slang and TOML, which C# `CodeLanguages.Languages()` adds.
    #[must_use]
    pub fn languages(&self) -> Vec<CodeLanguage> {
        let mut out: Vec<CodeLanguage> = catalog()
            .languages
            .iter()
            .filter(|info| info.scope.is_some() && !info.extensions.is_empty())
            .map(code_language_of)
            .collect();
        for id in ["d", "slang", "toml"] {
            if !out.iter().any(|l| l.id == id) {
                if let Some(language) = special_language(id) {
                    out.push(language);
                }
            }
        }
        out.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    /// Every extension (with its dot, lower case) some language claims, sorted.
    #[must_use]
    pub fn known_extensions(&self) -> Vec<String> {
        let mut out: Vec<String> = catalog().by_extension.keys().cloned().collect();
        out.extend(self.custom_extensions.keys().cloned());
        for ext in OWN_EXTENSION_NAMES {
            out.push((*ext).to_owned());
        }
        out.sort();
        out.dedup();
        out
    }

    /// The language with this id or alias (`csharp`, `C#`, `Rust`), compared without regard to case.
    #[must_use]
    pub fn language_for_id(&self, id: &str) -> Option<CodeLanguage> {
        self.lookup_language(id).map(|hit| self.code_language(&hit))
    }

    /// The language an extension (`.rs` or `rs`) selects.
    #[must_use]
    pub fn language_for_extension(&self, extension: &str) -> Option<CodeLanguage> {
        let mut ext = extension.to_ascii_lowercase();
        if !ext.starts_with('.') {
            ext.insert(0, '.');
        }
        self.by_extension(&ext).map(|hit| self.code_language(&hit))
    }

    /// The language `path` resolves to, when a grammar is there to highlight it.
    #[must_use]
    pub fn language_for_file(&self, path: &str, first_line: Option<&str>) -> Option<CodeLanguage> {
        let hit = self.resolve_hit(path, first_line, true)?;
        hit.scope.as_ref()?;
        Some(self.code_language(&hit))
    }

    /// The language `path` would resolve to with nothing set by hand: the associations, its name and its extension, for
    /// saying what Auto Detect would pick. C# `Detect`. A file set to plain text still has one.
    #[must_use]
    pub fn language_for_file_without_override(
        &self,
        path: &str,
        first_line: Option<&str>,
    ) -> Option<CodeLanguage> {
        let hit = self.resolve_hit(path, first_line, false)?;
        hit.scope.as_ref()?;
        Some(self.code_language(&hit))
    }

    /// The grammar scope `path` would resolve to with nothing set by hand, see
    /// [`Self::language_for_file_without_override`].
    #[must_use]
    pub fn scope_for_file_without_override(
        &self,
        path: &str,
        first_line: Option<&str>,
    ) -> Option<String> {
        self.resolve_hit(path, first_line, false)?.scope
    }

    /// The grammar scope `path` resolves to.
    #[must_use]
    pub fn scope_for_file(&self, path: &str, first_line: Option<&str>) -> Option<String> {
        self.resolve_hit(path, first_line, true)?.scope
    }

    /// The id of the language that goes with a grammar scope (`source.cs` is `csharp`), C# `LanguageIdOf`.
    #[must_use]
    pub fn language_id_of_scope(&self, scope: &str) -> Option<String> {
        match scope {
            "source.d" => return Some("d".to_owned()),
            "source.toml" => return Some("toml".to_owned()),
            "source.hidl" => return Some("hidl".to_owned()),
            _ => {}
        }
        let catalog = catalog();
        catalog
            .scope_language
            .get(scope)
            .map(|&i| catalog.languages[i].id.clone())
    }

    /// Resolves the [`Language`] for `path` (plus optional first line for `#!` shebang detection). Languages the
    /// closed [`Language`] set has no variant for (Go, Ruby, Dockerfile ...) give `None` here and still resolve through
    /// [`Self::scope_for_file`] and [`Self::textmate_for_file`].
    #[must_use]
    pub fn detect(&self, path: &str, first_line: Option<&str>) -> Option<Language> {
        let hit = self.resolve_hit(path, first_line, true)?;
        language_of(&hit)
    }

    /// Resolves a [`Highlighter`] (with Markdown fence delegation enabled) for `path`.
    #[must_use]
    pub fn highlighter_for_file(
        &self,
        path: &str,
        first_line: Option<&str>,
    ) -> Option<Highlighter> {
        self.detect(path, first_line)
            .map(|lang| Highlighter::new(lang).with_fence_delegation(true))
    }

    /* -------------------------------------------------------------- resolution */

    fn code_language(&self, hit: &Hit) -> CodeLanguage {
        if let Some(special) = special_language(&hit.id) {
            return special;
        }
        let catalog = catalog();
        if let Some(&index) = catalog.by_id.get(&hit.id.to_ascii_lowercase()) {
            let mut language = code_language_of(&catalog.languages[index]);
            if let Some(scope) = &hit.scope {
                language.scope.clone_from(scope);
            }
            return language;
        }
        CodeLanguage {
            name: hit.id.clone(),
            id: hit.id.clone(),
            scope: hit.scope.clone().unwrap_or_default(),
            extensions: Vec::new(),
        }
    }

    /// The language an id, an alias or a grammar scope names.
    fn lookup_language(&self, key: &str) -> Option<Hit> {
        let lower = key.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        if let Some(scope) = special_scope(&lower) {
            return Some(Hit {
                id: lower,
                scope: Some(scope.to_owned()),
            });
        }
        let catalog = catalog();
        let by_name = catalog
            .by_id
            .get(&lower)
            .or_else(|| catalog.by_alias.get(&lower));
        if let Some(&index) = by_name {
            let info = &catalog.languages[index];
            if let Some(scope) = &info.scope {
                return Some(Hit {
                    id: info.id.clone(),
                    scope: Some(scope.clone()),
                });
            }
        }
        if self.has_grammar(key) {
            return Some(Hit {
                id: self
                    .language_id_of_scope(key)
                    .unwrap_or_else(|| key.to_owned()),
                scope: Some(key.to_owned()),
            });
        }
        Language::from_language_id(&lower).map(|language| self.hit_from_language(language))
    }

    fn hit_from_language(&self, language: Language) -> Hit {
        let scope = language.textmate_scope();
        Hit {
            id: self
                .language_id_of_scope(scope)
                .unwrap_or_else(|| language.id().to_owned()),
            scope: self.has_grammar(scope).then(|| scope.to_owned()),
        }
    }

    /// The first of these language ids that has a grammar.
    fn first_available(&self, ids: &[&str]) -> Option<Hit> {
        ids.iter().find_map(|id| self.lookup_language(id))
    }

    fn resolve_hit(&self, path: &str, first_line: Option<&str>, use_override: bool) -> Option<Hit> {
        if path.is_empty() {
            return None;
        }
        if use_override {
            if let Some(set) = self.overrides.get(&normalize_path_key(path)) {
                if set.eq_ignore_ascii_case(PLAIN_TEXT) {
                    return None;
                }
                if let Some(hit) = self.lookup_language(set) {
                    return Some(hit);
                }
            }
        }

        if !self.associations.is_empty() {
            let assoc = self.association_of(path).or_else(|| {
                let stripped = without_backup_suffix(path);
                if stripped.len() != path.len() {
                    self.association_of(stripped)
                } else {
                    None
                }
            });
            if let Some(id) = assoc {
                if id.eq_ignore_ascii_case(PLAIN_TEXT) {
                    return None;
                }
                if let Some(hit) = self.lookup_language(id) {
                    return Some(hit);
                }
            }
        }

        let name = file_name_of(path);
        let bare = without_backup_suffix(name);
        if let Some(found) = self.by_name_or_extension(bare) {
            return Some(found);
        }
        if bare.len() != name.len() {
            if let Some(whole) = self.by_name_or_extension(name) {
                return Some(whole);
            }
        }

        if dotted_extension(bare).is_none() {
            if let Some(line) = first_line {
                return self.by_interpreter(line);
            }
        }
        None
    }

    fn by_name_or_extension(&self, name: &str) -> Option<Hit> {
        let lower = name.to_ascii_lowercase();
        if let Some(ids) = by_name(&lower) {
            if let Some(hit) = self.first_available(ids) {
                return Some(hit);
            }
        }
        if let Some(ext) = dotted_extension(&lower) {
            if let Some(hit) = self.by_extension(ext) {
                return Some(hit);
            }
        }
        // File names that a grammar package lists (`filenames` of its language).
        let catalog = catalog();
        catalog.by_filename.get(&lower).and_then(|&index| {
            let info = &catalog.languages[index];
            Some(Hit {
                id: info.id.clone(),
                scope: Some(info.scope.clone()?),
            })
        })
    }

    /// The language an extension (dotted, lower case) selects: callers' registrations, the extensions Horizon
    /// maps itself, then the grammar packages' own lists, then the closed [`Language`] set.
    fn by_extension(&self, ext: &str) -> Option<Hit> {
        if let Some(scope) = self.custom_extensions.get(ext) {
            if let Some(hit) = self.lookup_language(scope) {
                return Some(hit);
            }
        }
        if let Some(ids) = by_own_extension(ext) {
            if let Some(hit) = self.first_available(ids) {
                return Some(hit);
            }
        }
        let catalog = catalog();
        if let Some(&index) = catalog.by_extension.get(ext) {
            let info = &catalog.languages[index];
            return Some(Hit {
                id: info.id.clone(),
                scope: info.scope.clone(),
            });
        }
        Language::from_extension(ext).map(|language| self.hit_from_language(language))
    }

    /// C# `CodeLanguages.Files` `byInterpreter`: the language of a `#!` line.
    fn by_interpreter(&self, first_line: &str) -> Option<Hit> {
        let program = interpreter_of(first_line)?;
        let ids: &[&str] = match program.to_ascii_lowercase().as_str() {
            "bash" | "sh" | "zsh" | "ksh" | "dash" => &["shellscript"],
            "python" => &["python"],
            "node" | "nodejs" | "bun" => &["javascript"],
            "deno" => &["typescript"],
            "ruby" => &["ruby"],
            "perl" => &["perl"],
            "php" => &["php"],
            "lua" => &["lua"],
            "pwsh" => &["powershell"],
            "rscript" => &["r"],
            _ => return None,
        };
        self.first_available(ids)
    }

    fn association_of(&self, path: &str) -> Option<&str> {
        let forward = path.replace('\\', "/");
        let name = file_name_of(&forward);
        for assoc in &self.associations {
            for pat in &assoc.patterns {
                let hit = if assoc.on_path {
                    matches_path_glob(pat, &forward)
                } else {
                    glob_match(pat, name)
                };
                if hit {
                    return Some(&assoc.language_id);
                }
            }
        }
        None
    }
}

fn code_language_of(info: &LanguageInfo) -> CodeLanguage {
    CodeLanguage {
        name: info.name.clone(),
        id: info.id.clone(),
        scope: info.scope.clone().unwrap_or_default(),
        extensions: info.extensions.clone(),
    }
}

/// The languages Horizon has grammars of its own for: C# `ForLanguageId` special-cases them.
fn special_scope(id: &str) -> Option<&'static str> {
    match id {
        "hidl" => Some("source.hidl"),
        "d" => Some("source.d"),
        "toml" => Some("source.toml"),
        "slang" => Some("source.hlsl"),
        _ => None,
    }
}

fn special_language(id: &str) -> Option<CodeLanguage> {
    let (name, extensions): (&str, &[&str]) = match id {
        "hidl" => ("HIDL", &[".hor", ".jab", ".hex-workspace"]),
        "d" => ("D", &[".d", ".di"]),
        "toml" => ("TOML", &[".toml"]),
        "slang" => ("Slang", &[".slang"]),
        _ => return None,
    };
    Some(CodeLanguage {
        name: name.to_owned(),
        id: id.to_owned(),
        scope: special_scope(id)?.to_owned(),
        extensions: extensions.iter().map(|e| (*e).to_owned()).collect(),
    })
}

/// The extensions `by_own_extension` answers for, for [`LanguageRegistry::known_extensions`].
const OWN_EXTENSION_NAMES: &[&str] = &[
    ".csproj",
    ".fsproj",
    ".vbproj",
    ".props",
    ".targets",
    ".svelte",
    ".vue",
    ".toml",
    ".rej",
    ".patch",
    ".tf",
    ".tfvars",
    ".hcl",
    ".hor",
    ".jab",
    ".hex-workspace",
    ".slang",
    ".d",
    ".di",
];

/// C# `CodeLanguages.Files` `byOwnExtension` together with `ownExtensions`: extensions Horizon decides itself, as
/// language ids in order of preference (the first one that has a grammar wins).
fn by_own_extension(ext: &str) -> Option<&'static [&'static str]> {
    Some(match ext {
        ".csproj" | ".fsproj" | ".vbproj" | ".props" | ".targets" => &["xml"],
        ".svelte" => &["svelte", "html"],
        ".vue" => &["vue", "html"],
        ".toml" => &["toml", "ini", "properties"],
        ".rej" | ".patch" => &["diff"],
        ".tf" | ".tfvars" => &["terraform", "hcl"],
        ".hcl" => &["hcl", "terraform"],
        ".hor" | ".jab" | ".hex-workspace" => &["hidl"],
        ".slang" => &["slang"],
        ".d" | ".di" => &["d"],
        _ => return None,
    })
}

/// C# `CodeLanguages.Files` `byName`: file names (lower case) that select a language, as ids in order of preference.
fn by_name(lower: &str) -> Option<&'static [&'static str]> {
    if lower.starts_with(".env.") {
        return Some(&["dotenv", "properties", "shellscript"]);
    }
    Some(match lower {
        "dockerfile" | "containerfile" => &["dockerfile"],
        "makefile" | "gnumakefile" => &["makefile"],
        "cmakelists.txt" => &["cmake"],
        "jenkinsfile" => &["groovy"],
        "gemfile" | "rakefile" | "vagrantfile" => &["ruby"],
        ".gitignore" | ".gitattributes" | ".dockerignore" | ".hex-link-ignore" => {
            &["ignore", "properties"]
        }
        ".editorconfig" => &["ini", "properties"],
        ".env" => &["dotenv", "properties", "shellscript"],
        ".bashrc" | ".bash_profile" | ".zshrc" | ".profile" => &["shellscript"],
        _ => return None,
    })
}

/// The extension of a file name as .NET `Path.GetExtension` has it: from the last dot, a leading dot included,
/// unless the name ends in the dot.
fn dotted_extension(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    (dot + 1 < name.len()).then(|| &name[dot..])
}

/// The program a `#!` line starts: `#!/usr/bin/env -S python3.11 -u` gives `python`.
fn interpreter_of(first_line: &str) -> Option<&str> {
    let rest = first_line
        .strip_prefix("#!")?
        .trim_start_matches([' ', '\t']);
    let mut parts = rest.split([' ', '\t']).filter(|s| !s.is_empty());
    let first = parts.next()?;
    let mut program = first.rsplit(['/', '\\']).next().unwrap_or(first);
    if program.eq_ignore_ascii_case("env") {
        program = "";
        for word in parts {
            if !word.starts_with('-') && !word.contains('=') {
                program = word;
                break;
            }
        }
    }
    let trimmed = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    (!trimmed.is_empty()).then_some(trimmed)
}

/// The member of the closed [`Language`] set that goes with a resolved language.
fn language_of(hit: &Hit) -> Option<Language> {
    if let Some(scope) = &hit.scope {
        let by_scope = match scope.as_str() {
            "source.hidl" => Some(Language::Hidl),
            "source.rust" => Some(Language::Rust),
            "source.cs" => Some(Language::CSharp),
            "source.wgsl" => Some(Language::Wgsl),
            "source.hlsl" | "source.slang" => Some(Language::Slang),
            "text.html.markdown" => Some(Language::Markdown),
            "source.json" | "source.json.comments" => Some(Language::Json),
            "source.toml" => Some(Language::Toml),
            "source.python" => Some(Language::Python),
            "source.js" | "source.js.jsx" => Some(Language::JavaScript),
            "source.ts" | "source.tsx" => Some(Language::TypeScript),
            "source.d" => Some(Language::D),
            "text.xml" | "text.xml.xsl" => Some(Language::Xml),
            "text.html.basic" | "text.html.derivative" => Some(Language::Html),
            "source.css" | "source.css.scss" | "source.css.less" => Some(Language::Css),
            "source.shell" => Some(Language::Shell),
            "source.ini" | "source.ignore" => Some(Language::Ini),
            "source.diff" => Some(Language::Diff),
            _ => None,
        };
        if by_scope.is_some() {
            return by_scope;
        }
    }
    Language::from_language_id(&hit.id)
}

/// Strips editor/merge backup suffixes (`a.cs.orig.bak` -> `a.cs`, `m.go.REMOTE_1234` -> `m.go`,
/// `name.~1~` -> `name`), matching C# `CodeLanguages.WithoutBackupSuffix`.
#[must_use]
pub fn without_backup_suffix(name: &str) -> &str {
    let name_start = name.rfind(['/', '\\']).map_or(0, |idx| idx + 1);
    let mut cur = name;
    loop {
        let next = strip_once(cur);
        if next.len() == cur.len()
            || next.len() <= name_start
            || (next.len() == name_start + 1 && next.ends_with('.'))
        {
            return cur;
        }
        cur = next;
    }
}

fn strip_once(name: &str) -> &str {
    const BACKUP_SUFFIXES: &[&str] = &[
        ".orig", ".bak", ".tmp", ".old", ".swp", ".swo", ".copy", ".new", ".save", ".dist",
        ".sample",
    ];
    const MERGE_SUFFIXES: &[&str] = &[".BACKUP", ".BASE", ".LOCAL", ".REMOTE"];

    if let Some(without_tilde) = name.strip_suffix('~') {
        if let Some(dot) = without_tilde.rfind(".~") {
            let digits = &without_tilde[dot + 2..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return &name[..dot];
            }
        }
        return without_tilde;
    }

    let lower = name.to_ascii_lowercase();
    for suffix in BACKUP_SUFFIXES {
        if lower.ends_with(suffix) {
            return &name[..name.len() - suffix.len()];
        }
    }

    for side in MERGE_SUFFIXES {
        if let Some(at) = name.rfind(side) {
            let rest = &name[at + side.len()..];
            if rest.is_empty()
                || (rest.starts_with('_')
                    && rest.len() > 1
                    && rest[1..].bytes().all(|b| b.is_ascii_digit()))
            {
                return &name[..at];
            }
        }
    }
    name
}

fn file_name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn normalize_path_key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn glob_specificity(glob: &str) -> u8 {
    if !glob.contains(['*', '?', '[', '{']) {
        3
    } else if let Some(rest) = glob.strip_prefix("*.") {
        if !rest.contains(['*', '?', '[', '{', '/']) {
            2
        } else {
            1
        }
    } else {
        1
    }
}

fn expand_braces(glob: &str) -> Vec<String> {
    let Some(open) = glob.find('{') else {
        return vec![glob.to_owned()];
    };
    let Some(rel_close) = glob[open..].find('}') else {
        return vec![glob.to_owned()];
    };
    let close = open + rel_close;
    let before = &glob[..open];
    let after = &glob[close + 1..];
    let mut out = Vec::new();
    for part in glob[open + 1..close].split(',') {
        out.extend(expand_braces(&format!("{before}{part}{after}")));
    }
    out
}

fn matches_path_glob(pattern: &str, path: &str) -> bool {
    if glob_match(pattern, path) {
        return true;
    }
    for (idx, _) in path.match_indices('/') {
        if glob_match(pattern, &path[idx + 1..]) {
            return true;
        }
    }
    false
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let n = txt.len();
    let mut cur = vec![false; n + 1];
    let mut next = vec![false; n + 1];
    cur[0] = true;

    let mut p = 0usize;
    while p < pat.len() {
        next.fill(false);
        match pat[p] {
            '*' => {
                if p + 1 < pat.len() && pat[p + 1] == '*' {
                    p += 2;
                    while p < pat.len() && pat[p] == '*' {
                        p += 1;
                    }
                    if p < pat.len() && pat[p] == '/' {
                        p += 1;
                        let mut any_before = false;
                        for t in 0..=n {
                            any_before |= cur[t];
                            next[t] = if t == 0 {
                                cur[0]
                            } else {
                                any_before && txt[t - 1] == '/'
                            };
                        }
                    } else {
                        let mut any = false;
                        for t in 0..=n {
                            any |= cur[t];
                            next[t] = any;
                        }
                    }
                } else {
                    p += 1;
                    let mut run = false;
                    for t in 0..=n {
                        if t > 0 && txt[t - 1] == '/' {
                            run = false;
                        }
                        run |= cur[t];
                        next[t] = run;
                    }
                }
            }
            '?' => {
                p += 1;
                for t in 1..=n {
                    next[t] = cur[t - 1] && txt[t - 1] != '/';
                }
            }
            ch => {
                p += 1;
                let lc = ch.to_ascii_lowercase();
                for t in 1..=n {
                    next[t] = cur[t - 1] && txt[t - 1].to_ascii_lowercase() == lc;
                }
            }
        }
        std::mem::swap(&mut cur, &mut next);
    }
    cur[n]
}
