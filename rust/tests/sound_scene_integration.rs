//! Application-level sound/scene integration through the real `GameEngine` and offline `AudioSystem`.
//! Uses real bundled Fighter2D Ogg content, silent offline mixer only (no device playback).
#![cfg(all(feature = "audio", feature = "assets"))]

#[path = "support/fighter2d.rs"]
mod fighter2d;

use std::sync::Arc;

use glam::Vec2;
use horizon::assets2d::{Assets2D, Registry};
use horizon::audio::{
    ActiveAudioListener2D, AudioBus, AudioMixer, OggStream, SceneAudioListener2D,
    SceneAudioSource2D, Sound,
};
use horizon::content::{ContentStore, MemorySource};
use horizon::prelude::*;
use horizon::sound::GameEngineAudioExt;

const RATE: u32 = 48_000;
const HIT: &str = "sounds/hit_light_0.ogg";

fn bundled(name: &str) -> Vec<u8> {
    let path = fighter2d::assets("sounds/hits").join(name.rsplit('/').next().unwrap());
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[derive(Default)]
struct Empty;
impl Scene for Empty {}

fn engine_with_scene() -> (GameEngine, Sound) {
    let mut files = MemorySource::new();
    files.insert(HIT, bundled(HIT)).unwrap();
    let source = r#"
let scene = {
  name: "stage",
  entities: [
    { name: "rig", transform_2d: { pos: vec(0, 0) },
      children: [ { name: "ear", type: "Horizon.Audio.AudioListener2D" } ] },
    { name: "bell", type: "Horizon.Audio.AudioSource2D", transform_2d: { pos: vec(300, 0) },
      properties: { SoundPath: "sounds/hit_light_0.ogg", Loop: true, MinDistance: 0, MaxDistance: 600, PanSpread: 300 } }
  ]
};
"#;
    files
        .insert("stage.hor", source.as_bytes().to_vec())
        .unwrap();
    files
        .insert(
            "quiet.hor",
            br#"let scene = { name: "quiet", entities: [ { name: "room", type: "Camera" } ] };"#
                .to_vec(),
        )
        .unwrap();

    let mut engine = GameEngine::default();
    engine
        .resources
        .insert(Assets2D::new(Arc::new(ContentStore::new(Arc::new(files)))));
    engine.install_offline_audio(RATE);
    engine.start(Empty);
    engine.tick(0.016);
    let clip = Sound::from_bytes(&bundled(HIT), HIT).unwrap();
    (engine, clip)
}

fn play(engine: &mut GameEngine, entity: &str) {
    let world = engine.scenes.world_mut().expect("scene");
    let id = world.find(entity).expect("entity");
    world
        .get_mut::<SceneAudioSource2D>(id)
        .expect("source")
        .play();
    engine.tick(0.016);
}

fn peak(output: &[f32], channel: usize) -> f32 {
    output
        .chunks(2)
        .map(|f| f[channel].abs())
        .fold(0.0, f32::max)
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn generation_scoped_scene_activation_and_retirement_stops_old_voices() {
    let (mut engine, _clip) = engine_with_scene();
    engine.replace_asset_scene("stage.hor", Registry::standard(), None, false, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    engine.tick(0.016);

    assert!(engine.audio().is_some());
    assert!(!engine.audio().unwrap().is_open());
    let mixer = engine.audio_mixer().unwrap();
    assert_eq!(mixer.playing(), 0);

    play(&mut engine, "bell");
    assert_eq!(mixer.playing(), 1);
    let out = engine.audio().unwrap().render_offline_frames(256).unwrap();
    assert!(peak(&out, 1) > 0.0);

    // Replace with a scene that has no audio: old generation retires, voices stop, listener removed.
    engine.replace_asset_scene("quiet.hor", Registry::standard(), None, false, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    engine.tick(0.016);
    assert_eq!(
        mixer.playing(),
        0,
        "retired scene must not leave voices playing"
    );
    let world = engine.scenes.world().unwrap();
    assert!(!world.resources.contains::<ActiveAudioListener2D>());

    // Reload stage: fresh activation, no stale voice count.
    engine.replace_asset_scene("stage.hor", Registry::standard(), None, true, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    engine.tick(0.016);
    assert_eq!(mixer.playing(), 0);
    play(&mut engine, "bell");
    assert_eq!(mixer.playing(), 1);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn master_voice_handle_loop_and_pause_hold_position_offline() {
    let (mut engine, clip) = engine_with_scene();
    engine.replace_asset_scene("stage.hor", Registry::standard(), None, false, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    engine.tick(0.016);

    let mixer = engine.audio_mixer().unwrap();
    mixer.set_master_volume(0.5);
    mixer.set_bus_volume(AudioBus::Effects, 0.5);

    let handle = mixer.play(Some(&clip), AudioBus::Effects, 1.0, 1.0, 0.0, true);
    assert!(mixer.is_playing(handle));
    let a = engine.audio().unwrap().render_offline_frames(256).unwrap();
    assert!(peak(&a, 0) > 0.0);
    assert!(a.iter().all(|s| s.abs() <= 0.3));

    // Pause holds position: mixing while paused returns silence and does not advance.
    engine.audio_mut().unwrap().pause();
    let paused1 = engine.audio().unwrap().render_offline_frames(256).unwrap();
    let paused2 = engine.audio().unwrap().render_offline_frames(256).unwrap();
    assert!(paused1.iter().all(|s| *s == 0.0));
    assert!(paused2.iter().all(|s| *s == 0.0));
    assert!(mixer.is_playing(handle));

    engine.audio_mut().unwrap().resume();
    let resumed = engine.audio().unwrap().render_offline_frames(256).unwrap();
    assert!(peak(&resumed, 0) > 0.0);
    assert!(mixer.is_playing(handle));

    // Voice handle can stop loop.
    mixer.stop(handle, 0.0);
    assert!(!mixer.is_playing(handle));
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn host_pause_and_occlusion_like_hidden_path_hold_offline_mix() {
    let (mut engine, clip) = engine_with_scene();
    engine.replace_asset_scene("stage.hor", Registry::standard(), None, false, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    engine.tick(0.016);
    let mixer = engine.audio_mixer().unwrap();
    let handle = mixer.play(Some(&clip), AudioBus::Effects, 1.0, 1.0, 0.0, true);

    let before = engine.audio().unwrap().render_offline_frames(128).unwrap();
    assert!(peak(&before, 0) > 0.0);

    horizon::sound::on_host_hidden(&mut engine, true);
    let hidden = engine.audio().unwrap().render_offline_frames(128).unwrap();
    assert!(hidden.iter().all(|s| *s == 0.0));
    assert!(mixer.is_playing(handle));

    horizon::sound::on_host_hidden(&mut engine, false);
    let after = engine.audio().unwrap().render_offline_frames(128).unwrap();
    assert!(peak(&after, 0) > 0.0);
    assert!(mixer.is_playing(handle));
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn bundled_stream_loops_and_stops_offline() {
    let bytes = bundled(HIT);
    let mixer = AudioMixer::new(RATE);
    let stream = OggStream::from_bytes(bytes, HIT).unwrap();
    let handle = mixer.play_music(Box::new(stream), 0.0, 1.0, true);
    let mut heard = 0.0f32;
    for _ in 0..20 {
        let out = mixer.render_frames(1024);
        heard = heard.max(peak(&out, 0));
    }
    assert!(heard > 0.0);
    assert!(mixer.is_playing(handle));
    mixer.stop(handle, 0.0);
    assert!(!mixer.is_playing(handle));
}
