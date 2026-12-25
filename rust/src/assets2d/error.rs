use std::fmt;

use horizon_content::ContentError;

/// What kind of asset a failed load was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Image,
    Font,
    SpriteSheet,
    Aseprite,
    Scene,
    Prefab,
    Sound,
}

impl fmt::Display for AssetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Image => "image",
            Self::Font => "font",
            Self::SpriteSheet => "sprite sheet",
            Self::Aseprite => "Aseprite file",
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Sound => "sound",
        })
    }
}

/// Why an asset did not load.
#[derive(Debug, Clone)]
pub enum AssetError {
    /// The content could not be read: missing, failed to fetch, or [`ContentError::Pending`]
    /// while a fetch is still running (see [`AssetError::is_pending`]).
    Content(ContentError),
    /// The bytes were read but are not a usable asset of that kind.
    Decode {
        path: String,
        kind: AssetKind,
        message: String,
    },
    /// The asset is larger than a bound allows.
    Limit { path: String, message: String },
    /// The scene's assets were released, so nothing more can be loaded into them.
    Released { scope: String },
}

impl AssetError {
    pub(crate) fn decode(path: &str, kind: AssetKind, message: impl ToString) -> Self {
        Self::Decode {
            path: path.to_owned(),
            kind,
            message: message.to_string(),
        }
    }

    pub(crate) fn limit(path: &str, message: impl Into<String>) -> Self {
        Self::Limit {
            path: path.to_owned(),
            message: message.into(),
        }
    }

    /// True while the file is still being fetched: ask again later instead of giving up.
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Content(error) if error.is_pending())
    }

    /// True when the file is not in the content source and no fetch for it is running.
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Content(ContentError::NotFound { .. }))
    }
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(error) => error.fmt(f),
            Self::Decode {
                path,
                kind,
                message,
            } => write!(f, "'{path}' is not a usable {kind}: {message}"),
            Self::Limit { path, message } => write!(f, "'{path}' is too large: {message}"),
            Self::Released { scope } => write!(f, "the assets of '{scope}' were released"),
        }
    }
}

impl std::error::Error for AssetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Content(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ContentError> for AssetError {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}
