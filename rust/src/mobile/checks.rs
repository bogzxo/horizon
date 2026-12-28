//! The checks C# `Horizon.Testing.Android/Checks/DeviceChecks.cs` runs on a phone, as pure
//! functions over what the host published, and [`DeviceChecksScene`] that runs and shows them.
//!
//! Translated: the display (the viewport is the surface), the surface (a generation was acquired
//! and not given up), storage (a committed save reads back, an abandoned one changes nothing and
//! leaves nothing beside it, paths outside the roots are refused) and the nested cache folder.
//! Not translated because the Rust engine has no counterpart: the asset index and reads (assets
//! are `include_bytes!` or `ContentStore` sources), the AAudio stream (`cpal`) and the graphics
//! device state.
//!
//! The checks run on the device, once, on frame 10 (C# waits for at least 10 frames) and write
//! `report.txt` and `report.json` when the scene was given a folder.

use super::{MobileSnapshot, SafeArea};
use crate::core::{Color, Rect};
use crate::desktop::{PlatformStorage, StorageBackend};
use crate::graphics::Font;
use crate::{Frame, Scene, SceneContext};
use glam::{Vec2, vec2};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// How a check ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// It does not apply here, which is said and is not a failure.
    Skipped,
}

/// One check: a name, whether it held and what was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCheck {
    pub name: &'static str,
    pub outcome: Outcome,
    pub detail: String,
}

impl DeviceCheck {
    fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            outcome: Outcome::Passed,
            detail: detail.into(),
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            outcome: Outcome::Failed,
            detail: detail.into(),
        }
    }

    fn skip(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            outcome: Outcome::Skipped,
            detail: detail.into(),
        }
    }
}

/// While the surface is there the engine draws at its size. `viewport` is the engine's logical
/// viewport, `scale_factor` its scale. A mismatch of more than a pixel is a resize that never got
/// through (C# `DeviceChecks.Display`).
#[must_use]
pub fn display_check(snapshot: &MobileSnapshot, viewport: Vec2, scale_factor: f32) -> DeviceCheck {
    let [w, h] = snapshot.display.pixels;
    let seen = format!(
        "viewport {}x{} logical at {scale_factor}, surface {w}x{h}, density {} ({} dpi), {:.1} Hz, {:?}",
        viewport.x,
        viewport.y,
        snapshot.display.scale,
        snapshot.display.density_dpi(),
        snapshot.display.timing.refresh_hz,
        snapshot.display.orientation()
    );
    if snapshot.display.is_empty() {
        return DeviceCheck::fail(
            "display.surface",
            format!("the surface has no size. {seen}"),
        );
    }
    let drawn = viewport * scale_factor;
    if (drawn.x - w as f32).abs() > 1.0 || (drawn.y - h as f32).abs() > 1.0 {
        return DeviceCheck::fail("display.surface", seen);
    }
    DeviceCheck::pass("display.surface", seen)
}

/// The safe area is whole numbers of nothing negative, leaves most of the surface and, on a phone,
/// has been looked at. Skipped where nothing covers the screen.
#[must_use]
pub fn safe_area_check(snapshot: &MobileSnapshot) -> DeviceCheck {
    let a: SafeArea = snapshot.safe_area;
    let seen = format!(
        "{a:?} of {}x{} px",
        snapshot.display.pixels[0], snapshot.display.pixels[1]
    );
    if !snapshot.platform.is_mobile() {
        return DeviceCheck::skip(
            "display.safe-area",
            "not applicable on desktop and in browsers",
        );
    }
    let finite = [a.left, a.top, a.right, a.bottom]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.0);
    let [w, h] = snapshot.display.pixels;
    let usable = a.usable(vec2(w as f32, h as f32), 1.0);
    if !finite || usable.width < w as f32 * 0.5 || usable.height < h as f32 * 0.5 {
        return DeviceCheck::fail("display.safe-area", seen);
    }
    DeviceCheck::pass("display.safe-area", seen)
}

/// A surface was acquired and not given up (C# `DeviceChecks.Surface`: generation at least 1).
#[must_use]
pub fn surface_check(snapshot: &MobileSnapshot) -> DeviceCheck {
    let seen = format!(
        "generation {}, suspended {}",
        snapshot.generation, snapshot.suspended
    );
    if snapshot.generation < 1 || snapshot.suspended {
        DeviceCheck::fail("surface.generation", seen)
    } else {
        DeviceCheck::pass("surface.generation", seen)
    }
}

/// C# `DeviceChecks.Storage`: a committed save reads back, a save never committed replaces
/// nothing and leaves no file beside it, and paths outside the app's folders are refused.
/// Writes under `state("device-checks")`, and takes its file away again.
pub fn storage_check(storage: &dyn StorageBackend) -> DeviceCheck {
    const NAME: &str = "storage.saves";
    let folder = match storage.state("device-checks") {
        Ok(folder) => folder,
        Err(e) => return DeviceCheck::fail(NAME, format!("state folder: {e}")),
    };
    let path = folder.join("save.txt");
    let write = |text: &str, commit: bool| -> Result<(), String> {
        let mut pending = storage.begin_write(&path).map_err(|e| e.to_string())?;
        pending
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
        if commit {
            pending.commit().map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    };
    let outcome = (|| -> Result<String, String> {
        write("first", true)?;
        write("second", true)?;
        if storage.read(&path).map_err(|e| e.to_string())? != b"second" {
            return Err("a committed save can't be read back".into());
        }
        write("abandoned", false)?;
        if storage.read(&path).map_err(|e| e.to_string())? != b"second" {
            return Err("an uncommitted save replaced the previous one".into());
        }
        let beside = std::fs::read_dir(&folder)
            .map(|entries| entries.flatten().filter(|e| e.path() != path).count())
            .unwrap_or(0);
        if beside > 0 {
            return Err(format!("{beside} temporary files left next to the save"));
        }
        let outside = folder
            .join("..")
            .join("..")
            .join("..")
            .join("..")
            .join("outside.txt");
        if storage.begin_write(&outside).is_ok() {
            return Err("a path outside the app folders was accepted".into());
        }
        if storage.exists(&outside) {
            return Err("exists returned true for a path outside the app folders".into());
        }
        Ok(format!(
            "commit and abandon in {}, outside paths rejected ({})",
            folder.display(),
            storage.kind()
        ))
    })();
    let _ = storage.delete(&path);
    match outcome {
        Ok(seen) => DeviceCheck::pass(NAME, seen),
        Err(why) => DeviceCheck::fail(NAME, why),
    }
}

/// C# `DeviceChecks.NestedCache`: a cache folder a few names deep is made under the cache, and
/// names that climb or start at the root are refused.
pub fn nested_cache_check(storage: &dyn StorageBackend) -> DeviceCheck {
    const NAME: &str = "storage.nested-cache";
    let nested = match storage.cache("Horizon/Horizon.Testing") {
        Ok(nested) if nested.is_dir() => nested,
        Ok(nested) => {
            return DeviceCheck::fail(NAME, format!("{} wasn't created", nested.display()));
        }
        Err(e) => return DeviceCheck::fail(NAME, e.to_string()),
    };
    for bad in ["../x", "/x", "a/../../x", ""] {
        if storage.cache(bad).is_ok() {
            return DeviceCheck::fail(NAME, format!("cache('{bad}') was accepted"));
        }
    }
    DeviceCheck::pass(NAME, format!("{}, parent paths rejected", nested.display()))
}

/// Every check, in the order of the report.
#[must_use]
pub fn run_all(
    snapshot: &MobileSnapshot,
    viewport: Vec2,
    scale_factor: f32,
    storage: &dyn StorageBackend,
) -> Vec<DeviceCheck> {
    vec![
        surface_check(snapshot),
        display_check(snapshot, viewport, scale_factor),
        safe_area_check(snapshot),
        storage_check(storage),
        nested_cache_check(storage),
    ]
}

/// Passed, failed and skipped counts.
#[must_use]
pub fn tally(checks: &[DeviceCheck]) -> (usize, usize, usize) {
    let count = |o| checks.iter().filter(|c| c.outcome == o).count();
    (
        count(Outcome::Passed),
        count(Outcome::Failed),
        count(Outcome::Skipped),
    )
}

fn label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "PASSED",
        Outcome::Failed => "FAILED",
        Outcome::Skipped => "SKIPPED",
    }
}

/// `report.txt`: one line a check.
#[must_use]
pub fn report_text(checks: &[DeviceCheck]) -> String {
    checks.iter().fold(String::new(), |mut text, c| {
        let _ = writeln!(text, "{} {}, {}", label(c.outcome), c.name, c.detail);
        text
    })
}

/// `report.json`: the counts and every check.
#[must_use]
pub fn report_json(checks: &[DeviceCheck]) -> String {
    let (passed, failed, skipped) = tally(checks);
    let mut json = format!(
        "{{\n  \"passed\": {passed},\n  \"failed\": {failed},\n  \"skipped\": {skipped},\n  \"checks\": ["
    );
    for (i, c) in checks.iter().enumerate() {
        let _ = write!(
            json,
            "{}\n    {{ \"name\": {}, \"outcome\": {}, \"detail\": {} }}",
            if i == 0 { "" } else { "," },
            quote(c.name),
            quote(label(c.outcome)),
            quote(&c.detail)
        );
    }
    json.push_str("\n  ]\n}\n");
    json
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The frame the checks run on, so the surface has been drawn into for a while first.
const CHECK_FRAME: u32 = 10;

/// Shows the display, the safe area, every finger on the screen and the check results. Insert a
/// [`MobileSnapshot`] first (the host does, see [`super::MobileServices::attach_to_engine`]); without
/// one it says so.
pub struct DeviceChecksScene {
    report_folder: Option<PathBuf>,
    frames: u32,
    results: Option<Vec<DeviceCheck>>,
    written: Option<Result<(), String>>,
}

impl DeviceChecksScene {
    /// `report_folder` gets `report.txt` and `report.json` when the checks have run, on Android
    /// the `checks` folder under [`super::android::external_files`] (`adb pull` reads it).
    #[must_use]
    pub fn new(report_folder: Option<PathBuf>) -> Self {
        Self {
            report_folder,
            frames: 0,
            results: None,
            written: None,
        }
    }

    #[must_use]
    pub fn results(&self) -> Option<&[DeviceCheck]> {
        self.results.as_deref()
    }

    #[cfg(target_arch = "wasm32")]
    fn write_report(_folder: &Path, _checks: &[DeviceCheck]) -> Result<(), String> {
        Err("a browser has no writable folder".into())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_report(folder: &Path, checks: &[DeviceCheck]) -> Result<(), String> {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        std::fs::write(folder.join("report.txt"), report_text(checks))
            .map_err(|e| e.to_string())?;
        std::fs::write(folder.join("report.json"), report_json(checks)).map_err(|e| e.to_string())
    }
}

impl Scene for DeviceChecksScene {
    fn name(&self) -> &'static str {
        "mobile device checks"
    }

    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        self.frames += 1;
        let snapshot = ctx.resources.get::<MobileSnapshot>().cloned();
        if self.frames == CHECK_FRAME && self.results.is_none() {
            let storage = PlatformStorage::current();
            let checks = match &snapshot {
                Some(s) => run_all(s, ctx.viewport.size(), ctx.scale_factor, storage.as_ref()),
                None => vec![DeviceCheck::fail(
                    "platform.snapshot",
                    "no MobileSnapshot in the engine resources. The host must call MobileServices::attach_to_engine",
                )],
            };
            if let Some(folder) = &self.report_folder {
                self.written = Some(Self::write_report(folder, &checks));
            }
            self.results = Some(checks);
        }

        let font = Font::inter();
        let canvas = &mut frame.ui_canvas;
        let view = ctx.viewport;
        canvas.fill_rect(view, Color::rgb8(18, 20, 26));

        // The safe area as a frame inside the viewport, every finger as a ring
        if let Some(s) = &snapshot {
            let usable = s.safe_area.usable(view.size(), f64::from(ctx.scale_factor));
            canvas.stroke_rect(usable, 0.0, 2.0, Color::rgb8(80, 200, 120));
        }
        for touch in ctx.input.touches() {
            let r = 36.0;
            canvas.stroke_rect(
                Rect::new(touch.position.x - r, touch.position.y - r, 2.0 * r, 2.0 * r),
                r,
                3.0,
                Color::rgb8(240, 180, 60),
            );
        }

        let inset = snapshot
            .as_ref()
            .map_or(Rect::new(0.0, 0.0, view.width, view.height), |s| {
                s.safe_area.usable(view.size(), f64::from(ctx.scale_factor))
            });
        let mut y = inset.y + 16.0;
        let x = inset.x + 16.0;
        let mut line = |canvas: &mut crate::graphics::Canvas, text: &str, color: Color| {
            canvas.text(&font, text, vec2(x, y), 14.0, color);
            y += 20.0;
        };
        match &self.results {
            None => line(
                canvas,
                &format!(
                    "device checks run in frame {CHECK_FRAME}, current frame: {}",
                    self.frames
                ),
                Color::WHITE,
            ),
            Some(results) => {
                let (passed, failed, skipped) = tally(results);
                line(
                    canvas,
                    &format!("{passed} passed, {failed} failed, {skipped} skipped"),
                    if failed == 0 {
                        Color::rgb8(120, 220, 140)
                    } else {
                        Color::rgb8(240, 100, 100)
                    },
                );
                for c in results {
                    let color = match c.outcome {
                        Outcome::Passed => Color::rgb8(190, 230, 200),
                        Outcome::Failed => Color::rgb8(240, 120, 120),
                        Outcome::Skipped => Color::rgb8(180, 180, 190),
                    };
                    line(canvas, &format!("{} {}", label(c.outcome), c.name), color);
                    line(
                        canvas,
                        &format!("    {}", c.detail),
                        Color::rgb8(150, 155, 165),
                    );
                }
                if let Some(written) = &self.written {
                    let text = match written {
                        Ok(()) => "report written".to_owned(),
                        Err(e) => format!("can't write the report: {e}"),
                    };
                    line(canvas, &text, Color::rgb8(150, 155, 165));
                }
            }
        }
        ctx.commands.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{MemoryStorage, StorageBackend};
    use crate::mobile::{MobileDisplay, MobilePlatform};
    use std::sync::Arc;

    fn snapshot(pixels: [u32; 2], safe: SafeArea, platform: MobilePlatform) -> MobileSnapshot {
        MobileSnapshot {
            platform,
            display: MobileDisplay::new(pixels, 2.0, Default::default()),
            safe_area: safe,
            generation: 1,
            suspended: false,
            memory_warnings: 0,
        }
    }

    #[test]
    fn the_viewport_has_to_be_the_surface() {
        let s = snapshot([2400, 1080], SafeArea::NONE, MobilePlatform::Android);
        assert_eq!(
            display_check(&s, vec2(1200.0, 540.0), 2.0).outcome,
            Outcome::Passed
        );
        assert_eq!(
            display_check(&s, vec2(1000.0, 540.0), 2.0).outcome,
            Outcome::Failed
        );
        let none = snapshot([0, 0], SafeArea::NONE, MobilePlatform::Android);
        assert_eq!(
            display_check(&none, vec2(1.0, 1.0), 1.0).outcome,
            Outcome::Failed
        );
    }

    #[test]
    fn the_surface_has_to_be_acquired_and_not_given_up() {
        let mut s = snapshot([1, 1], SafeArea::NONE, MobilePlatform::Android);
        assert_eq!(surface_check(&s).outcome, Outcome::Passed);
        s.suspended = true;
        assert_eq!(surface_check(&s).outcome, Outcome::Failed);
        s.suspended = false;
        s.generation = 0;
        assert_eq!(surface_check(&s).outcome, Outcome::Failed);
    }

    #[test]
    fn the_safe_area_check() {
        let covered = snapshot(
            [2400, 1080],
            SafeArea {
                left: 84.0,
                top: 0.0,
                right: 84.0,
                bottom: 60.0,
            },
            MobilePlatform::Android,
        );
        assert_eq!(safe_area_check(&covered).outcome, Outcome::Passed);
        let negative = snapshot(
            [2400, 1080],
            SafeArea {
                left: -1.0,
                ..SafeArea::NONE
            },
            MobilePlatform::Ios,
        );
        assert_eq!(safe_area_check(&negative).outcome, Outcome::Failed);
        let huge = snapshot(
            [2400, 1080],
            SafeArea {
                left: 1500.0,
                ..SafeArea::NONE
            },
            MobilePlatform::Ios,
        );
        assert_eq!(safe_area_check(&huge).outcome, Outcome::Failed);
        let desktop = snapshot([800, 600], SafeArea::NONE, MobilePlatform::Other);
        assert_eq!(safe_area_check(&desktop).outcome, Outcome::Skipped);
    }

    #[test]
    fn the_nested_cache_check_refuses_climbing_names() {
        // Memory storage has no folders to make, so it can only fail this check, honestly
        let memory: Arc<MemoryStorage> = Arc::new(MemoryStorage::new());
        let backend: &dyn StorageBackend = &memory;
        assert_eq!(nested_cache_check(backend).outcome, Outcome::Failed);
    }

    #[test]
    fn the_reports_say_every_check() {
        let checks = vec![
            DeviceCheck::pass("a", "fine"),
            DeviceCheck::fail("b", "quote \" and \\ and\nnewline"),
            DeviceCheck::skip("c", "n/a"),
        ];
        assert_eq!(tally(&checks), (1, 1, 1));
        let text = report_text(&checks);
        assert!(text.starts_with("PASSED a, fine\nFAILED b, "));
        let json = report_json(&checks);
        assert!(json.contains("\"failed\": 1"));
        assert!(json.contains("quote \\\" and \\\\ and\\nnewline"));
        assert!(json.contains("\"outcome\": \"SKIPPED\""));
    }
}
