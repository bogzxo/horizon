//! Display text is resolved at use time. Authored keys stay in their widgets.
//! User-entered text, terminal output and document contents are always literal.
pub use horizon_content::localization::{LocaleSnapshot, Localization};
use std::cell::RefCell;

/// A UI-specific dictionary takes precedence over the game's language.
#[derive(Clone, Default)]
pub struct Locale {
    pub(crate) game: Option<LocaleSnapshot>,
    pub(crate) strings: Option<LocaleSnapshot>,
}

impl Locale {
    pub fn resolve_text<'a>(&'a self, text: &'a str) -> &'a str {
        let Some(key) = text.strip_prefix('@') else {
            return text;
        };
        if key.starts_with('@') {
            return key;
        }
        if key.is_empty() {
            return text;
        }
        if let Some(own) = &self.strings
            && own.has(key)
        {
            return own.resolve_text(text);
        }
        self.game
            .as_ref()
            .map_or(text, |game| game.resolve_text(text))
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        fn same(a: &Option<LocaleSnapshot>, b: &Option<LocaleSnapshot>) -> bool {
            match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => a.generation() == b.generation() && a.same_source(b),
                _ => false,
            }
        }
        same(&self.game, &other.game) && same(&self.strings, &other.strings)
    }
    pub(crate) fn over(&self, parent: &Self) -> Self {
        Self {
            game: self.game.as_ref().or(parent.game.as_ref()).cloned(),
            strings: self.strings.as_ref().or(parent.strings.as_ref()).cloned(),
        }
    }
    pub(crate) fn enter(&self) -> Guard {
        Guard(ACTIVE.replace(Some(self.clone())))
    }
}

thread_local! {
    static ACTIVE:RefCell<Option<Locale>>=const {RefCell::new(None)};
}

/// The current measure, update or paint context. Cloning shares dictionary storage.
pub fn current() -> Locale {
    ACTIVE.with_borrow(|l| l.clone().unwrap_or_default())
}

/// Use a borrowed translation without holding a thread-local borrow across widget code.
pub fn with_text<R>(text: &str, f: impl FnOnce(&str) -> R) -> R {
    if !text.starts_with('@') {
        return f(text);
    }
    f(current().resolve_text(text))
}

pub(crate) struct Guard(Option<Locale>);
impl Drop for Guard {
    fn drop(&mut self) {
        ACTIVE.set(self.0.take());
    }
}

/// Scope all UI work during a host callback, including manually updated views.
pub fn with_game<R>(game: Option<LocaleSnapshot>, f: impl FnOnce() -> R) -> R {
    let _guard = Locale {
        game,
        strings: None,
    }
    .enter();
    f()
}
