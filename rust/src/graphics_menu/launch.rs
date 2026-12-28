//! Sparse opt-in 2D launch settings. Names and numeric units are menu row IDs
//! and values, including percentages for scale and zero-based choice indices.
//! A named launch skips saved edits. Pins protect those edits from being
//! overwritten when the host reports a temporary launch or fallback.
use super::{GraphicsMenu, Settings, prefs, rows};
use crate::desktop::StorageBackend;
use horizon_hidl::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

pub type Values = BTreeMap<String, f32>;
pub const FILE_NAME: &str = "game.graphics.hor";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Project {
    pub defaults: Values,
    pub default_preset: Option<String>,
    pub presets: BTreeMap<String, Values>,
}

fn object(value: &Value) -> Result<&[(String, Value)], String> {
    match value {
        Value::Object(entries) => Ok(entries),
        _ => Err("Expected a graphics object.".into()),
    }
}
fn numbers(value: &Value) -> Result<Values, String> {
    let mut out = Values::new();
    for (id, v) in object(value)? {
        let value = match v {
            Value::Number(v) => *v as f32,
            Value::Bool(b) if matches!(id.as_str(), rows::VSYNC | rows::FXAA) => {
                u8::from(*b) as f32
            }
            Value::String(name) => {
                let choices: &[&str] = match id.as_str() {
                    rows::MODE => &rows::MODES,
                    rows::POLICY => &rows::POLICIES,
                    rows::SCALER => &rows::SCALERS,
                    rows::COMPOSITION => &rows::COMPOSITIONS,
                    rows::VSYNC | rows::FXAA => &["Off", "On"],
                    _ => &[],
                };
                choices
                    .iter()
                    .position(|choice| name.eq_ignore_ascii_case(choice))
                    .ok_or_else(|| format!("Invalid value '{name}' for {id}"))?
                    as f32
            }
            _ => return Err(format!("Expected a graphics value for {id}")),
        };
        if !value.is_finite() || out.insert(id.clone(), value).is_some() {
            return Err(format!("Invalid or duplicate value for {id}"));
        }
    }
    Ok(out)
}
fn encode(values: &Values) -> Value {
    Value::Object(
        values
            .iter()
            .map(|(id, v)| (id.clone(), Value::Number(f64::from(*v))))
            .collect(),
    )
}
fn literal(source: &str) -> Result<Value, String> {
    horizon_hidl::read_data("graphics", source).map_err(|e| e.message)
}
fn check_value(settings: &Settings, id: &str, v: f32) -> Result<(), String> {
    let row = settings
        .get(id)
        .ok_or_else(|| format!("Unknown graphics setting '{id}'"))?;
    if !v.is_finite() || (row.normalize(v) - v).abs() > 1e-5 {
        return Err(format!("Invalid graphics value {id}={v}"));
    }
    Ok(())
}

const CATALOG_IDS: &[&str] = &[
    rows::MONITOR,
    rows::MODE,
    rows::RESOLUTION,
    rows::REFRESH,
    rows::VSYNC,
    rows::FPS_CAP,
    rows::POLICY,
    rows::SCALE,
    rows::SHORT_EDGE,
    rows::SCALER,
    rows::SHARPNESS,
    rows::FXAA,
    rows::COMPOSITION,
];

impl Project {
    /// Validates preset names (1–96 UTF-8 bytes), defaultPreset existence, and membership in the
    /// canonical 2D graphics catalog without requiring a live `Settings` instance.
    pub fn validate_catalog(&self) -> Result<(), String> {
        if let Some(name) = &self.default_preset
            && !self.presets.contains_key(name)
        {
            return Err(format!("Unknown default graphics preset '{name}'"));
        }
        for name in self.presets.keys() {
            if name.is_empty()
                || name.len() > 96
                || name.trim() != name
                || name.chars().any(char::is_control)
            {
                return Err(format!(
                    "Invalid preset name '{name}': preset names must be 1–96 UTF-8 bytes with no leading/trailing whitespace or control characters"
                ));
            }
        }
        for values in std::iter::once(&self.defaults).chain(self.presets.values()) {
            for (id, &value) in values {
                if !CATALOG_IDS.contains(&id.as_str()) {
                    return Err(format!("Unknown graphics setting '{id}'"));
                }
                if !value.is_finite() {
                    return Err(format!("Invalid graphics value {id}={value}"));
                }
            }
        }
        Ok(())
    }

    pub fn validate(&self, settings: &Settings) -> Result<(), String> {
        self.validate_catalog()?;
        for values in std::iter::once(&self.defaults).chain(self.presets.values()) {
            for (id, &value) in values {
                check_value(settings, id, value)?;
            }
        }
        Ok(())
    }

    fn parse(source: &str) -> Result<Self, String> {
        let root = literal(source)?;
        let mut p = Self::default();
        let mut seen = BTreeSet::new();
        for (key, value) in object(&root)? {
            if !seen.insert(key) {
                return Err(format!("Duplicate field {key}"));
            }
            match (key.as_str(), value) {
                ("version", Value::Number(1.0)) | ("defaultPreset", Value::Null) => {}
                ("defaultPreset", Value::String(name)) => p.default_preset = Some(name.clone()),
                ("defaults", v) => p.defaults = numbers(v)?,
                ("presets", v) => {
                    for (name, values) in object(v)? {
                        if p.presets.insert(name.clone(), numbers(values)?).is_some() {
                            return Err(format!("Duplicate preset {name}"));
                        }
                    }
                }
                _ => {
                    return Err(format!(
                        "Unknown field in the graphics settings of the project: {key}"
                    ));
                }
            }
        }
        Ok(p)
    }

    pub fn load(storage: &dyn StorageBackend, root: &Path) -> Result<Self, String> {
        let path = root.join(FILE_NAME);
        let Some(text) = prefs::read_text(storage, &path)? else {
            return Ok(Self::default());
        };
        let project = Self::parse(&text).map_err(|err| format!("{}: {err}", path.display()))?;
        project
            .validate_catalog()
            .map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(project)
    }

    /// Validate both versions before opening the replacement. A changed
    /// project is serialized canonically. Unchanged source retains comments.
    pub fn save(
        &self,
        storage: &dyn StorageBackend,
        root: &Path,
        settings: &Settings,
    ) -> Result<(), String> {
        self.validate(settings)?;
        let path = root.join(FILE_NAME);
        let previous = prefs::read_text(storage, &path)?;
        if let Some(text) = &previous {
            let old = Self::parse(text)?;
            old.validate(settings)?;
            if old == *self {
                return Ok(());
            }
        }
        let mut fields = vec![
            ("version".into(), Value::Number(1.)),
            ("defaults".into(), encode(&self.defaults)),
        ];
        if let Some(name) = &self.default_preset {
            fields.push(("defaultPreset".into(), Value::String(name.clone())));
        }
        fields.push((
            "presets".into(),
            Value::Object(
                self.presets
                    .iter()
                    .map(|(name, values)| (name.clone(), encode(values)))
                    .collect(),
            ),
        ));
        replace(storage, &path, previous.as_deref(), &Value::Object(fields)).map(|_| ())
    }
}

fn replace(
    storage: &dyn StorageBackend,
    path: &Path,
    previous: Option<&str>,
    value: &Value,
) -> Result<String, String> {
    use std::io::Write;
    let source = horizon_hidl::write_data("graphics", value).map_err(|e| e.message)?;
    let mut w = storage.begin_write(path).map_err(|e| e.to_string())?;
    w.write_all(source.as_bytes()).map_err(|e| e.to_string())?;
    if prefs::read_text(storage, path)?.as_deref() != previous {
        return Err(format!("{} was changed while saving", path.display()));
    }
    w.commit().map_err(|e| e.to_string())?;
    Ok(source)
}

#[derive(Debug, Default, Clone)]
pub struct Resolution {
    pub preset: Option<String>,
    pub requested: Values,
    pub inactive: Values,
    pub pinned: BTreeSet<String>,
}
fn parse_values(text: &str) -> Result<Values, String> {
    let mut out = Values::new();
    for item in text.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (values, errors) = Settings::parse(item);
        if !errors.is_empty() {
            return Err(errors.join(", "));
        }
        for (id, v) in values {
            if out.insert(id.clone(), v).is_some() {
                return Err(format!("Duplicate graphics setting {id}"));
            }
        }
    }
    Ok(out)
}

pub struct Launch {
    storage: Arc<dyn StorageBackend>,
    path: PathBuf,
    previous: Option<String>,
    pub project: Project,
    pub saved: Values,
    preset: Option<String>,
    overrides: Values,
}

impl Launch {
    pub fn load(
        storage: Arc<dyn StorageBackend>,
        root: impl AsRef<Path>,
        saved_path: impl Into<PathBuf>,
        cli_preset: Option<&str>,
        cli_values: &str,
    ) -> Result<Self, String> {
        Self::load_with(storage, root, saved_path, cli_preset, cli_values, |key| {
            std::env::var(key).ok()
        })
    }

    pub fn load_with(
        storage: Arc<dyn StorageBackend>,
        root: impl AsRef<Path>,
        saved_path: impl Into<PathBuf>,
        cli_preset: Option<&str>,
        cli_values: &str,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let root = env("HORIZON_GAME_GRAPHICS_ROOT")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.as_ref().to_owned());
        if storage.capabilities().file_system && (!root.is_absolute() || !root.is_dir()) {
            return Err(format!(
                "Invalid graphics project directory {}",
                root.display()
            ));
        }
        let path = saved_path.into();
        if path == root.join(FILE_NAME) {
            return Err(
                "The graphics settings of the project and of the user must have different paths"
                    .into(),
            );
        }
        let project = Project::load(storage.as_ref(), &root)?;
        let previous = prefs::read_text(storage.as_ref(), &path)?;
        let saved = previous.as_deref().map_or(Ok(Values::new()), |s| {
            literal(s)
                .and_then(|v| numbers(&v))
                .map_err(|err| format!("{}: {err}", path.display()))
        })?;
        let (preset, mut overrides) = if let Some(p) = cli_preset {
            (Some(p.to_owned()), Values::new())
        } else {
            (
                env("HORIZON_GAME_GRAPHICS_PRESET").filter(|s| !s.trim().is_empty()),
                parse_values(&env("HORIZON_GAME_GRAPHICS_VALUES").unwrap_or_default())?,
            )
        };
        overrides.extend(parse_values(cli_values)?);
        Ok(Self {
            storage,
            path,
            previous,
            project,
            saved,
            preset,
            overrides,
        })
    }

    /// Seed a new sparse save from legacy scene preferences. Existing saved
    /// values take priority. The legacy file stays under the caller's control.
    pub fn import_scene(&mut self, state: &rows::GraphicsState) {
        let settings = rows::build(state, &[], rows::GraphicsOptions::default());
        for item in settings.items() {
            self.saved.entry(item.id.clone()).or_insert(item.running());
        }
    }

    /// Stage a complete validated request, preserving the running state until
    /// the host calls report. No edits or saver installation occur on failure.
    pub fn install(self, menu: &mut GraphicsMenu) -> Result<Resolution, String> {
        use rows::*;
        let mut staged = menu.settings().clone();
        if menu.has_requests()
            || menu.is_confirming()
            || staged.has_pending()
            || menu.phase() == &super::ApplyPhase::Applying
        {
            return Err(
                "Can't apply launch options while the graphics menu has pending changes".into(),
            );
        }
        self.project.validate(&staged)?;
        for (id, &v) in &self.saved {
            check_value(&staged, id, v)?;
        }
        let mut result = Resolution {
            preset: self.preset.clone().or(self.project.default_preset.clone()),
            requested: self.project.defaults.clone(),
            ..Default::default()
        };
        if let Some(name) = &result.preset {
            result.requested.extend(
                self.project
                    .presets
                    .get(name)
                    .ok_or_else(|| format!("Unknown graphics preset '{name}'"))?
                    .clone(),
            );
        }
        if self.preset.is_some() {
            result
                .pinned
                .extend(result.requested.keys().chain(self.saved.keys()).cloned());
        } else {
            result.requested.extend(self.saved.clone());
        }
        result.pinned.extend(self.overrides.keys().cloned());
        result.requested.extend(self.overrides);
        // Rebuild dependent lists before considering their indices.
        for id in [
            MODE,
            MONITOR,
            RESOLUTION,
            REFRESH,
            VSYNC,
            FPS_CAP,
            POLICY,
            SCALER,
            SCALE,
            SHORT_EDGE,
            SHARPNESS,
            FXAA,
            COMPOSITION,
        ] {
            let Some(&v) = result.requested.get(id) else {
                continue;
            };
            check_value(&staged, id, v)?;
            if staged.get(id).is_some_and(|s| s.unavailable.is_some()) {
                result.inactive.insert(id.to_owned(), v);
                result.requested.remove(id);
                continue;
            }
            staged.stage(id, v).map_err(|e| e.to_string())?;
            if matches!(id, MODE | MONITOR | RESOLUTION | POLICY | SCALER) {
                reconcile(&mut staged, &menu.monitors, menu.running());
            }
        }
        for id in self.saved.keys() {
            staged.mark_chosen(id);
        }
        for (id, &v) in &result.requested {
            check_value(&staged, id, v)?;
        }
        let monitors = menu.monitors.clone();
        let options = menu.options();
        let snapshot = move |state: &GraphicsState| -> Values {
            let mut settings = build(state, &monitors, options);
            sync_running(&mut settings, state, &monitors);
            settings
                .items()
                .iter()
                .map(|s| (s.id.clone(), s.running()))
                .collect()
        };
        let pins = result.pinned.clone();
        let mut saved = self.saved;
        let mut previous = self.previous;
        menu.settings = staged;
        let mut baseline = snapshot(menu.running());
        menu.set_launch_saver(move |actual, starting| {
            let current = snapshot(actual);
            if starting {
                // The first report includes host fallbacks, not player edits.
                baseline = current;
                return Ok(());
            }
            let mut next = saved.clone();
            for (id, &v) in &current {
                if !pins.contains(id) && baseline.get(id) != Some(&v) {
                    next.insert(id.clone(), v);
                }
            }
            if next != saved {
                let value = encode(&next);
                previous = Some(replace(
                    self.storage.as_ref(),
                    &self.path,
                    previous.as_deref(),
                    &value,
                )?);
                saved = next;
            }
            baseline = current;
            Ok(())
        });
        Ok(result)
    }
}
