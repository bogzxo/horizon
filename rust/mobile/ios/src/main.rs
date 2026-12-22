//! Horizon Testing on iOS (C# `Horizon.Testing.iOS/AppDelegate.cs`).
//!
//! `winit` supplies the application and scene delegates itself, so there is no counterpart of
//! `HorizonSceneDelegate`: `main` is all the app is. The same file builds on a desktop, where it
//! runs the checks in a window with the platform's own storage.

use horizon::mobile::ProcessSettings;
use horizon::mobile::checks::DeviceChecksScene;
use horizon::{EngineConfig, GameEngine};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let documents = prepare()?;

    let settings = ProcessSettings::read_file(&documents);
    for problem in &settings.problems {
        eprintln!("{problem}");
    }
    for (name, value) in &settings.values {
        // SAFETY: nothing has been started yet that reads the environment.
        unsafe { std::env::set_var(name, value) };
    }

    // Documents is what Info.plist's file sharing shows in the Files app, so the report is there
    GameEngine::new(EngineConfig::new("Horizon Testing", 1280, 720))
        .run(DeviceChecksScene::new(Some(documents.join("checks"))))?;
    Ok(())
}

/// Points the app's storage at the container's folders and returns its Documents folder.
#[cfg(target_os = "ios")]
fn prepare() -> Result<PathBuf, Box<dyn std::error::Error>> {
    use horizon::desktop::PlatformPaths;
    use horizon::mobile::{MobileStorage, ios};
    let home = PlatformPaths::home()?;
    MobileStorage::new(ios::storage_roots_for_home(&home)?).install();
    Ok(ios::documents_for_home(&home))
}

/// A desktop keeps its own storage, and the checks' report goes beside the temp folder's files.
#[cfg(not(target_os = "ios"))]
fn prepare() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(std::env::temp_dir().join("horizon-testing"))
}
