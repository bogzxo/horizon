//! Window placement kept between runs through [`PlatformStorage`]: a file in the state folder on
//! a desktop, a local-storage entry in a browser (where the position is never known and so is
//! never saved). The program says when to load and save; nothing here runs on its own.

use super::bounds::WindowBounds;
use super::error::PlatformError;
use super::storage::PlatformStorage;
use std::path::PathBuf;

const FILE_NAME: &str = "window-bounds.txt";

/// Where one program's window bounds are kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundsStore {
    app: String,
}

impl BoundsStore {
    /// `app` names the program's folder, as `PlatformPaths::state(app)` does.
    #[must_use]
    pub fn new(app: impl Into<String>) -> Self {
        Self { app: app.into() }
    }

    #[must_use]
    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn path(&self) -> Result<PathBuf, PlatformError> {
        Ok(PlatformStorage::state(&self.app)?.join(FILE_NAME))
    }

    /// The saved bounds, `None` when nothing was saved yet. A file that cannot be understood is
    /// an error, so the caller can say so and carry on with its own size.
    pub fn load(&self) -> Result<Option<WindowBounds>, PlatformError> {
        let path = self.path()?;
        match PlatformStorage::read_to_string(&path) {
            Ok(text) => decode_bounds(&text).map(Some),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, bounds: &WindowBounds) -> Result<(), PlatformError> {
        if !bounds.is_valid() {
            return Err(PlatformError::invalid(
                "window bounds",
                "the size is zero, nothing worth saving",
            ));
        }
        PlatformStorage::write_string(&self.path()?, &encode_bounds(bounds))
    }

    pub fn clear(&self) -> Result<(), PlatformError> {
        PlatformStorage::delete(&self.path()?)
    }
}

/// Text form of the bounds: `key=value` lines, the position left out when unknown.
#[must_use]
pub fn encode_bounds(bounds: &WindowBounds) -> String {
    let mut text = String::new();
    if let Some([x, y]) = bounds.position {
        text.push_str(&format!("x={x}\ny={y}\n"));
    }
    text.push_str(&format!(
        "width={}\nheight={}\nmaximized={}\nscale={}\n",
        bounds.size[0], bounds.size[1], bounds.maximized, bounds.scale_factor
    ));
    text
}

/// Reads [`encode_bounds`] text. Unknown keys are skipped so newer files still load.
pub fn decode_bounds(text: &str) -> Result<WindowBounds, PlatformError> {
    let (mut x, mut y, mut width, mut height) = (None, None, None, None);
    let mut maximized = false;
    let mut scale = 1.0f32;
    let bad = |key: &str| PlatformError::invalid("window bounds", format!("bad value for {key}"));
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "x" => x = Some(value.parse::<i32>().map_err(|_| bad("x"))?),
            "y" => y = Some(value.parse::<i32>().map_err(|_| bad("y"))?),
            "width" => width = Some(value.parse::<u32>().map_err(|_| bad("width"))?),
            "height" => height = Some(value.parse::<u32>().map_err(|_| bad("height"))?),
            "maximized" => maximized = value.parse::<bool>().map_err(|_| bad("maximized"))?,
            "scale" => {
                scale = value
                    .parse::<f32>()
                    .ok()
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .ok_or_else(|| bad("scale"))?;
            }
            _ => {}
        }
    }
    let (Some(width), Some(height)) = (width, height) else {
        return Err(PlatformError::invalid(
            "window bounds",
            "width or height is missing",
        ));
    };
    let mut bounds = WindowBounds::new(x.zip(y).map(|(x, y)| [x, y]), [width, height], maximized);
    bounds.scale_factor = scale;
    if bounds.is_valid() {
        Ok(bounds)
    } else {
        Err(PlatformError::invalid("window bounds", "the size is zero"))
    }
}
