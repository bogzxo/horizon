//! The activity of Horizon Testing on Android (C# `Horizon.Testing.Android/TestingActivity.cs`).
//!
//! `android_main` is what `NativeActivity` calls on its own thread. It keeps the `AndroidApp` for
//! the engine's event loop, reads `horizon.env`, points the app's storage at its private folders
//! and runs the device checks.
//!
//! This is the only crate with `unsafe`: the C ABI name `android_main` needs `#[unsafe(no_mangle)]`
//! and `std::env::set_var` is unsafe in edition 2024.

use horizon::mobile::android;
use horizon::mobile::checks::DeviceChecksScene;
use horizon::mobile::{MobileStorage, ProcessSettings, SETTINGS_FILE};
use horizon::{EngineConfig, GameEngine};
use winit::platform::android::activity::AndroidApp;

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("Horizon"),
    );
    if let Err(e) = run(app) {
        log::error!("Horizon Testing stopped: {e}");
    }
}

fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
    android::install(app.clone())?;

    // Storage first: it's what the settings and the report are found by
    let roots = android::storage_roots(&app)?;
    let files = roots.files.clone();
    MobileStorage::new(roots).install();

    // `horizon.env` in the files folder, applied the way the process environment would be. Done
    // before the engine starts any thread of its own, which is the only time `set_var` is sound.
    let settings = ProcessSettings::read_file(&files);
    for problem in &settings.problems {
        log::warn!("{problem}");
    }
    for (name, value) in &settings.values {
        log::info!("{SETTINGS_FILE}: {name} is set");
        // SAFETY: nothing else has been started that reads the environment, see above.
        unsafe { std::env::set_var(name, value) };
    }

    // Install APK assets via AssetManager before running scenes so ContentStore::global()
    // resolves packaged content in place without unpacking it.
    match android::install_asset_source(&app, None) {
        Ok(source) => log::info!(
            "APK asset source installed ({} indexed files under {:?})",
            source.index().len(),
            source.roots()
        ),
        Err(e) => log::warn!("APK asset source unavailable: {e}"),
    }

    // `adb pull` reads the shared folder without `run-as`
    let report = android::external_files(&app).map(|folder| folder.join("checks"));
    GameEngine::new(EngineConfig::new("Horizon Testing", 1280, 720))
        .run(DeviceChecksScene::new(report))?;
    Ok(())
}
