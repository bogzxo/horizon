//! What the page's own authored texts are shown as (`UIComponent.Resolve`).
//!
//! A text that starts with `@` is a key into the active language (`@@` is one `@` written on purpose); anything else is
//! the text itself. The authored text stays where it is, in the settings and the page's texts: what is measured, painted,
//! clipped and hit is what this gives, and a search, a key, an id or a stored value is never one of them. Plain text
//! makes no allocation.

use std::borrow::Cow;

/// `text` as it is shown in the active language, borrowed unless a translation was found for a key.
pub(super) fn resolved(text: &str) -> Cow<'_, str> {
    if !text.starts_with('@') {
        return Cow::Borrowed(text);
    }
    crate::localization::with_text(text, |shown| {
        if shown == text {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(shown.to_owned())
        }
    })
}

/// Looks up `key` (starting with `@`) in the active language, falling back to `fallback` when no translation
/// is installed so default English stays unchanged while hosts may localize built-in notices and keyboard help.
pub(super) fn localized<'a>(key: &str, fallback: &'a str) -> Cow<'a, str> {
    crate::localization::with_text(key, |shown| {
        if shown == key {
            Cow::Borrowed(fallback)
        } else {
            Cow::Owned(shown.to_owned())
        }
    })
}
