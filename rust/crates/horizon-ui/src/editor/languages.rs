use super::{CodeEditor, FoldsBy, Highlighter, Language};
use horizon_syntax::registry::PLAIN_TEXT;
use horizon_text::TextDocument;

pub(super) enum Selection {
    Builtin(Language),
    File { path: String, interpreter: String },
    Scope(String),
    Plain,
    Manual,
}

impl CodeEditor {
    pub fn set_language(&mut self, language: Language) {
        self.select_syntax(Selection::Builtin(language));
    }

    /// Use the full registry, including aliases and custom grammar scopes.
    /// An unknown id leaves the previous selection intact.
    pub fn set_language_id(&mut self, id: &str) -> bool {
        if id.eq_ignore_ascii_case(PLAIN_TEXT) {
            self.select_syntax(Selection::Plain);
        } else if let Some(info) = self.registry.language_for_id(id) {
            if let Some(lang) = Language::from_language_id(&info.id)
                && (info.scope.is_empty() || info.scope == lang.textmate_scope())
            {
                self.select_syntax(Selection::Builtin(lang));
            } else if !info.scope.is_empty() {
                self.select_syntax(Selection::Scope(info.scope));
            } else {
                return false;
            }
        } else {
            return false;
        }
        true
    }

    /// Follow file associations, path overrides and interpreter changes on the next highlight.
    pub fn set_file_path(&mut self, path: &str) {
        if matches!(&self.selection, Selection::File{path:previous,..} if previous==path) {
            self.ensure_highlight();
            return;
        }
        self.execution_line = None;
        self.select_syntax(Selection::File {
            path: path.to_owned(),
            interpreter: String::new(),
        });
    }

    /// Whether tags are written at the caret. The first is whether code is there beside them, the second whether they are
    /// those of HTML, some of which have no closing one.
    pub(super) fn has_tags(&self) -> Option<(bool, bool)> {
        self.kind_of_tags().map(|(beside_code, html)| (beside_code.unwrap_or_else(|| self.is_in_script()), html))
    }

    /// The same, with `None` where it depends on the caret whether code is there.
    fn kind_of_tags(&self) -> Option<(Option<bool>, bool)> {
        let ends = |endings: &[&str]| {
            matches!(&self.selection, Selection::File { path, .. } if endings.iter().any(|end| path.ends_with(end)))
        };
        if ends(&[".vue", ".svelte"]) {
            return Some((Some(true), true));
        }
        match self.language {
            Language::Html => Some((None, true)),
            Language::Xml => Some((Some(false), false)),
            _ => ends(&[".tsx", ".jsx"]).then_some((Some(true), false)),
        }
    }

    /// Does an edit at the caret. One in the name of a tag changes the tag that belongs to it as well.
    pub(super) fn edit_linked(&mut self, edit: impl FnOnce(&mut TextDocument)) {
        let tags = self.kind_of_tags().filter(|_| self.linked_editing);
        let link = tags.and_then(|(beside_code, _)| {
            self.doc.linked_tag(|| beside_code.unwrap_or_else(|| self.is_in_script()))
        });
        edit(&mut self.doc);
        if let Some(link) = link {
            self.doc.rename_linked_tag(&link);
        }
    }

    /// Whether the caret is between the tags of a script of a page.
    fn is_in_script(&self) -> bool {
        const LINES: usize = 5_000;
        let caret = self.doc.caret();
        (caret.line.saturating_sub(LINES)..=caret.line).rev().find_map(|line| {
            let text = self.doc.line_at(line);
            let text = if line == caret.line { &text[..caret.column] } else { text };
            let (begins, ends) = (text.rfind("<script"), text.rfind("</script"));
            (begins.is_some() || ends.is_some()).then_some(begins > ends)
        }) == Some(true)
    }

    pub(super) fn select_syntax(&mut self, selection: Selection) {
        self.selection = selection;
        self.refresh_selection(true);
        self.rehighlight_full();
    }

    // Engines are cached by the registry. Keep their per-document incremental state across edits
    // unless the registry changed or a new interpreter actually selected another grammar.
    pub(super) fn refresh_selection(&mut self, force: bool) -> bool {
        let registry_changed = self.registry_version != self.registry.version();
        if !force && !registry_changed && self.syntax().version == self.doc.version() {
            return false;
        }
        self.registry_version = self.registry.version();
        let (language, scope) = match &mut self.selection {
            Selection::Manual => return false,
            Selection::File { path, interpreter } => {
                let first = self
                    .doc
                    .lines()
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default();
                let line = if first.starts_with("#!") { first } else { "" };
                if !force && !registry_changed && interpreter == line {
                    return false;
                }
                line.clone_into(interpreter);
                (
                    self.registry.detect(path, Some(first)),
                    self.registry.scope_for_file(path, Some(first)),
                )
            }
            _ if !force && !registry_changed => return false,
            Selection::Plain => (None, None),
            Selection::Builtin(lang) => (Some(*lang), Some(lang.textmate_scope().to_owned())),
            Selection::Scope(scope) => {
                let lang = self
                    .registry
                    .language_id_of_scope(scope)
                    .as_deref()
                    .and_then(Language::from_language_id);
                (lang, Some(scope.clone()))
            }
        };
        if !force
            && !registry_changed
            && self.syntax().textmate.as_ref().map(|tm| tm.scope_name()) == scope.as_deref()
            && language.is_none_or(|lang| lang == self.language)
        {
            return false;
        }
        let textmate = scope
            .as_deref()
            .and_then(|name| self.registry.textmate_for_scope(name));
        self.plain_text = textmate.is_none() && language.is_none();
        self.folds_by = FoldsBy::of(language, scope.as_deref());
        self.replace_grammar(textmate);
        // The closed language enum still supplies editing helpers and the lexer fallback.
        self.language = language.unwrap_or(Language::Rust);
        if let Some(language) = language {
            Self::apply_language_comments(&mut self.doc, language);
        } else {
            let (line, start, end) = match scope.as_deref().unwrap_or("") {
                "source.ruby" | "source.yaml" | "source.perl" | "source.perl.6"
                | "source.dockerfile" | "source.makefile" | "source.r" | "source.cmake"
                | "source.coffee" => ("#", "", ""),
                "source.powershell" => ("#", "<#", "#>"),
                "source.lua" => ("--", "--[[", "]]"),
                "source.sql" | "source.plsql" => ("--", "/*", "*/"),
                "source.go"
                | "source.java"
                | "source.c"
                | "source.cpp"
                | "source.objc"
                | "source.objcpp"
                | "source.swift"
                | "source.groovy"
                | "source.php"
                | "source.dart"
                | "source.scala"
                | "source.kotlin"
                | "source.json.comments"
                | "source.tsx"
                | "source.js.jsx" => ("//", "/*", "*/"),
                "text.tex" | "text.tex.latex" => ("%", "", ""),
                "source.clojure" => (";", "", ""),
                "text.html.derivative" | "text.html.markdown" => ("", "<!--", "-->"),
                _ => ("", "", ""),
            };
            self.doc.set_line_comment(line);
            self.doc.set_block_comment(start, end);
        }
        self.highlighter = Highlighter::new(self.language).with_fence_delegation(true);
        self.invalidate_highlight_dependents();
        true
    }
}
