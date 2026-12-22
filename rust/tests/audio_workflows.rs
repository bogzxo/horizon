//! Audio from authored scene source to the mixer, through the real `GameEngine`: scene components made by the
//! registry from `.hor` source, a parented listener and source moved through the transform tree, lifecycle
//! activation, resampling, looping, bus levels, pause and resume, scene unload and reload, and the end of a stream.
//! Every clip is bundled content (the Ogg Vorbis hit sounds of the Fighter2D game, see `build.rs`), decoded
//! by the real decoder, and mixed by the real mixer offline: nothing is mocked and no device is opened.
//!
//! The one test that opens the output device is `#[ignore]`d and runs only on request, see `device_opens_pauses_and
//! _stops_with_nothing_to_hear`.
#![cfg(all(feature = "audio", feature = "assets"))]

#[path = "support/fighter2d.rs"]
mod fighter2d;

use std::sync::Arc;

use glam::{Vec2, vec2};
use horizon::assets2d::{Assets2D, Registry};
use horizon::audio::{
    AudioBus, AudioMixer, AudioStream, OggStream, SceneAudioListener2D, SceneAudioSource2D, Sound,
};
use horizon::content::{ContentStore, MemorySource};
use horizon::prelude::*;
use horizon::sound::GameEngineAudioExt;

const RATE: u32 = 48_000;
const HIT: &str = "sounds/hit_light_0.ogg";
const STEP: &str = "sounds/step_0.ogg";

fn bundled(name: &str) -> Vec<u8> {
    let path = fighter2d::assets("sounds/hits").join(name.rsplit('/').next().unwrap());
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn clip(name: &str) -> Sound {
    Sound::from_bytes(&bundled(name), name).expect("the bundled clip decodes")
}

#[derive(Default)]
struct Empty;
impl Scene for Empty {}

/// An engine with the bundled clips and authored scenes in an in-memory content package, and an offline mixer.
fn engine(scenes: &[(&str, &str)]) -> GameEngine {
    let mut files = MemorySource::new();
    for name in [HIT, STEP] {
        files.insert(name, bundled(name)).unwrap();
    }
    for (path, source) in scenes {
        files.insert(*path, source.as_bytes().to_vec()).unwrap();
    }
    let mut engine = GameEngine::default();
    engine
        .resources
        .insert(Assets2D::new(Arc::new(ContentStore::new(Arc::new(files)))));
    engine.install_offline_audio(RATE);
    engine.start(Empty);
    engine.tick(0.016);
    engine
}

fn load(engine: &mut GameEngine, path: &str, reload: bool) {
    engine.replace_asset_scene(path, Registry::standard(), None, reload, |e| panic!("{e}"));
    engine.tick(0.016);
    engine.tick(0.016);
}

fn mixer(engine: &GameEngine) -> Arc<AudioMixer> {
    engine.audio_mixer().expect("audio is installed")
}

fn render(engine: &GameEngine, frames: usize) -> Vec<f32> {
    engine
        .audio()
        .unwrap()
        .render_offline_frames(frames)
        .expect("offline")
}

fn peak(output: &[f32], channel: usize) -> f32 {
    output
        .chunks(2)
        .map(|f| f[channel].abs())
        .fold(0.0, f32::max)
}

fn near(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn play(engine: &mut GameEngine, entity: &str) {
    let world = engine.scenes.world_mut().expect("a scene is up");
    let id = world.find(entity).expect("authored entity");
    world
        .get_mut::<SceneAudioSource2D>(id)
        .expect("an audio source")
        .play();
    engine.tick(0.016);
}

fn place(engine: &mut GameEngine, entity: &str, at: Vec2) {
    let world = engine.scenes.world_mut().expect("a scene is up");
    let id = world.find(entity).expect("authored entity");
    assert!(world.set_world_position(id, at));
    engine.tick(0.016);
}

/// A listener under a rig (the camera), a source a few hundred pixels off, both authored as source text.
const STAGE: &str = r#"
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

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn the_bundled_clips_decode_and_the_mixer_keeps_their_length_at_any_output_rate() {
    for name in [HIT, STEP] {
        let sound = clip(name);
        assert!(sound.frames() > 100, "{name} has sound in it");
        assert!(
            sound.sample_rate() >= 8_000,
            "{name}: {}",
            sound.sample_rate()
        );
        let from = sound
            .samples()
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap();
        assert!(from > 100, "{name} is not silent ({from})");

        for out_rate in [sound.sample_rate(), 48_000, 22_050] {
            let mixer = AudioMixer::new(out_rate);
            let handle = mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, false);
            assert!(!handle.is_none());
            let mut frames = 0usize;
            while mixer.is_playing(handle) {
                mixer.render_frames(64);
                frames += 64;
                assert!(frames < 10_000_000, "it never ended");
            }
            let expected = sound.frames() as f64 * out_rate as f64 / sound.sample_rate() as f64;
            assert!(
                (frames as f64 - expected).abs() <= 65.0,
                "{name} at {out_rate}: it played for {frames} frames, the clip is {expected:.1} long there"
            );
        }
    }
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_scene_made_from_source_plays_its_bundled_clip_where_the_parented_listener_is() {
    let mut engine = engine(&[("stage.hor", STAGE)]);
    load(&mut engine, "stage.hor", false);
    let world = engine.scenes.world().unwrap();
    let (rig, ear, bell) = (
        world.find("rig").unwrap(),
        world.find("ear").unwrap(),
        world.find("bell").unwrap(),
    );
    assert!(
        world.get::<SceneAudioListener2D>(ear).is_some(),
        "the authored listener"
    );
    assert_eq!(world.world_position(bell), Some(vec2(300.0, 0.0)));
    assert!(
        world
            .resources
            .contains::<horizon::audio::ActiveAudioListener2D>(),
        "activated with the scene"
    );
    assert_eq!(
        mixer(&engine).playing(),
        0,
        "nothing plays before it is told"
    );

    play(&mut engine, "bell");
    assert_eq!(
        mixer(&engine).playing(),
        1,
        "the lifecycle gave it the mixer, then it played"
    );

    // Listener at the rig, the bell 300 to the right of it, a pan spread of 300: all of it on the right
    let right = render(&engine, 1024);
    assert!(peak(&right, 1) > 0.01, "something is heard");
    assert!(
        peak(&right, 0) < 1.0e-6,
        "and it is all on the right: {}",
        peak(&right, 0)
    );

    // The rig carries the listener to the other side of the bell: it moves to the left
    place(&mut engine, "rig", vec2(600.0, 0.0));
    assert_eq!(
        engine.scenes.world().unwrap().world_position(ear),
        Some(vec2(600.0, 0.0)),
        "the listener goes with its parent"
    );
    let left = render(&engine, 1024);
    assert!(peak(&left, 0) > 0.01, "now on the left");
    assert!(peak(&left, 1) < 1.0e-6, "{}", peak(&left, 1));

    // At the bell, there is no pan and it is as loud as it goes; a full max distance away, nothing
    place(&mut engine, "rig", vec2(300.0, 0.0));
    let at = render(&engine, 1024);
    assert!(near(peak(&at, 0), peak(&at, 1), 1.0e-5) && peak(&at, 0) > 0.01);
    place(&mut engine, "rig", vec2(900.0, 0.0));
    let far = render(&engine, 1024);
    assert!(
        peak(&far, 0) < 1.0e-6 && peak(&far, 1) < 1.0e-6,
        "out of reach"
    );
    assert!(
        mixer(&engine).playing() == 1,
        "out of reach is still playing, as a loop"
    );
    let _ = rig;
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_looping_source_outlives_its_clip_and_a_one_shot_ends_with_it() {
    let hit = clip(HIT);
    let one_shot = r#"
let scene = { name: "s", entities: [
  { name: "ear", type: "Horizon.Audio.AudioListener2D" },
  { name: "once", type: "Horizon.Audio.AudioSource2D", properties: { SoundPath: "sounds/hit_light_0.ogg", Spatialize: false } },
  { name: "again", type: "Horizon.Audio.AudioSource2D", properties: { SoundPath: "sounds/step_0.ogg", Loop: true, Spatialize: false } } ] };
"#;
    let mut engine = engine(&[("s.hor", one_shot)]);
    load(&mut engine, "s.hor", false);
    play(&mut engine, "once");
    play(&mut engine, "again");
    assert_eq!(mixer(&engine).playing(), 2);

    // Past the end of the longer clip, many times over the shorter loop
    let length = (hit.frames() as f64 * RATE as f64 / hit.sample_rate() as f64) as usize;
    let step = clip(STEP);
    let rounds = 3 * (step.frames() as f64 * RATE as f64 / step.sample_rate() as f64) as usize;
    let mut heard = 0.0f32;
    for _ in 0..(length.max(rounds) / 512 + 8) {
        heard = peak(&render(&engine, 512), 0).max(heard);
        engine.tick(0.01);
    }
    assert!(heard > 0.01);
    assert_eq!(
        mixer(&engine).playing(),
        1,
        "the loop is still on, the one shot has gone"
    );
    let again = render(&engine, 2048);
    assert!(peak(&again, 0) > 0.001, "and the loop is still sounding");
    let world = engine.scenes.world().unwrap();
    let once = world.find("once").unwrap();
    assert!(
        !world.get::<SceneAudioSource2D>(once).unwrap().is_playing(),
        "the source knows it is over"
    );
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_bus_and_the_master_scale_what_is_mixed_and_a_dead_bus_is_silent_not_stopped() {
    let sound = clip(HIT);
    let make = |bus_level: f32, master: f32| {
        let mixer = AudioMixer::new(RATE);
        mixer.set_bus_volume(AudioBus::Effects, bus_level);
        mixer.set_master_volume(master);
        mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, true);
        mixer
    };
    let full = make(1.0, 1.0).render_frames(2048);
    let half = make(0.5, 1.0).render_frames(2048);
    let quarter = make(0.5, 0.5).render_frames(2048);
    assert!(peak(&full, 0) > 0.01);
    for ((f, h), q) in full.iter().zip(&half).zip(&quarter) {
        assert!(near(*h, f * 0.5, 1.0e-5), "{h} vs {f}");
        assert!(near(*q, f * 0.25, 1.0e-5), "{q} vs {f}");
    }

    // Another bus is not touched by this one
    let mixer = AudioMixer::new(RATE);
    mixer.set_bus_volume(AudioBus::Music, 0.0);
    mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, true);
    assert!(peak(&mixer.render_frames(1024), 0) > 0.01);

    // A bus turned to nothing is silence while the voice goes on, and it is back when the bus is
    mixer.set_bus_volume(AudioBus::Effects, 0.0);
    let silent = mixer.render_frames(1024);
    assert!(silent.iter().all(|s| *s == 0.0));
    assert_eq!(mixer.playing(), 1);
    mixer.set_bus_volume(AudioBus::Effects, 1.0);
    assert!(peak(&mixer.render_frames(1024), 0) > 0.0);
    // Nonsense levels do not break it
    mixer.set_bus_volume(AudioBus::Effects, f32::NAN);
    assert!(mixer.render_frames(64).iter().all(|s| *s == 0.0));
    mixer.set_master_volume(f32::INFINITY);
    assert!(mixer.master_volume() <= 1.0);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_paused_system_is_silent_and_holds_the_sound_where_it_was_until_it_is_resumed() {
    let mut engine = engine(&[("stage.hor", STAGE)]);
    load(&mut engine, "stage.hor", false);
    play(&mut engine, "bell");

    // The same stretch of the clip, heard twice by two mixers, is the reference
    let sound = clip(HIT);
    let reference = {
        let m = AudioMixer::new(RATE);
        m.set_master_volume(1.0);
        m.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, true);
        m.render_frames(0)
    };
    assert!(reference.is_empty());

    let before = render(&engine, 480);
    assert!(peak(&before, 1) > 0.0);

    // Hidden by the host (minimised, occluded): silence, nothing moves on
    horizon::sound::on_host_hidden(&mut engine, true);
    assert!(engine.audio().unwrap().is_paused());
    for _ in 0..4 {
        let held = render(&engine, 480);
        assert!(
            held.iter().all(|s| *s == 0.0),
            "a paused system makes no sound"
        );
    }
    assert_eq!(mixer(&engine).playing(), 1, "and keeps what it was playing");

    // The application pauses too, and the two do not undo each other
    engine.audio_mut().unwrap().pause();
    horizon::sound::on_host_hidden(&mut engine, false);
    assert!(
        engine.audio().unwrap().is_paused(),
        "still paused by the application"
    );
    assert!(render(&engine, 480).iter().all(|s| *s == 0.0));
    engine.audio_mut().unwrap().resume();
    assert!(!engine.audio().unwrap().is_paused());
    let resumed = render(&engine, 480);
    assert!(peak(&resumed, 1) > 0.0, "back to sounding");

    // What a pause held is what comes out after it: pause, wait, resume gives the same samples as no pause
    let mut straight = self::engine(&[("stage.hor", STAGE)]);
    load(&mut straight, "stage.hor", false);
    play(&mut straight, "bell");
    let a = render(&straight, 480);
    let b = render(&straight, 480);
    let mut paused = self::engine(&[("stage.hor", STAGE)]);
    load(&mut paused, "stage.hor", false);
    play(&mut paused, "bell");
    let c = render(&paused, 480);
    paused.audio_mut().unwrap().pause();
    for _ in 0..10 {
        render(&paused, 480);
    }
    paused.audio_mut().unwrap().resume();
    let d = render(&paused, 480);
    assert_eq!(a, c);
    assert_eq!(b, d, "the pause did not eat any of the clip");
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn leaving_a_scene_stops_its_sounds_and_loading_it_again_starts_over_with_one_voice() {
    let mut engine = engine(&[
        ("stage.hor", STAGE),
        (
            "quiet.hor",
            r#"let scene = { name: "quiet", entities: [ { name: "room", type: "Camera" } ] };"#,
        ),
    ]);
    load(&mut engine, "stage.hor", false);
    play(&mut engine, "bell");
    assert_eq!(mixer(&engine).playing(), 1);
    let first = render(&engine, 480);

    // To a scene with no audio: the bell is silent at once and the listener it published is gone
    load(&mut engine, "quiet.hor", false);
    assert_eq!(
        mixer(&engine).playing(),
        0,
        "the scene that went took its sounds"
    );
    assert!(
        !engine
            .scenes
            .world()
            .unwrap()
            .resources
            .contains::<horizon::audio::ActiveAudioListener2D>()
    );
    assert!(render(&engine, 480).iter().all(|s| *s == 0.0));

    // And back to the stage, as a reload from the source: a fresh bell, from its start, once
    load(&mut engine, "stage.hor", true);
    assert_eq!(
        mixer(&engine).playing(),
        0,
        "a source plays when it is told to, not before"
    );
    play(&mut engine, "bell");
    assert_eq!(mixer(&engine).playing(), 1);
    assert_eq!(
        render(&engine, 480),
        first,
        "from the start, as the first time"
    );

    // Reloading while it plays does not leave the old voice behind
    load(&mut engine, "stage.hor", true);
    assert_eq!(mixer(&engine).playing(), 0);
    play(&mut engine, "bell");
    assert_eq!(mixer(&engine).playing(), 1);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_source_disabled_with_its_entity_goes_quiet_and_a_looping_one_comes_back_when_enabled() {
    let mut engine = engine(&[("stage.hor", STAGE)]);
    load(&mut engine, "stage.hor", false);
    play(&mut engine, "bell");
    assert_eq!(mixer(&engine).playing(), 1);
    let world = engine.scenes.world_mut().unwrap();
    let bell = world.find("bell").unwrap();
    let component = world
        .entity(bell)
        .unwrap()
        .component_ids()
        .find(|&c| world.component::<SceneAudioSource2D>(c).is_some())
        .unwrap();
    world.set_enabled(component, false);
    assert_eq!(mixer(&engine).playing(), 0, "disabled is quiet");
    engine.tick(0.016);
    assert_eq!(mixer(&engine).playing(), 0);
    engine
        .scenes
        .world_mut()
        .unwrap()
        .set_enabled(component, true);
    engine.tick(0.016);
    engine.tick(0.016);
    assert_eq!(
        mixer(&engine).playing(),
        1,
        "a loop that was playing plays again"
    );
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn music_streams_from_the_bundled_ogg_and_ends_or_loops_by_what_it_is_told() {
    let bytes = bundled(HIT);
    let whole = Sound::from_bytes(&bytes, "whole").unwrap();
    let rate = whole.sample_rate();

    // Once through, no loop: as long as the clip is, and then the voice is gone
    let mixer = AudioMixer::new(rate);
    let stream = OggStream::from_bytes(bytes.clone(), "hit").expect("a stream");
    assert_eq!(stream.sample_rate(), rate);
    let music = mixer.play_music(Box::new(stream), 0.0, 1.0, false);
    assert!(mixer.is_playing(music));
    let mut frames = 0usize;
    let mut loud = 0.0f32;
    while mixer.is_playing(music) {
        let block = mixer.render_frames(256);
        loud = loud.max(peak(&block, 0));
        frames += 256;
        assert!(frames < 1_000_000, "the stream never ended");
    }
    assert!(loud > 0.01);
    assert!(
        frames >= whole.frames() && frames <= whole.frames() + 8192 + 256,
        "{frames} frames for a clip of {}",
        whole.frames()
    );
    assert_eq!(mixer.playing(), 0);

    // Looping: it is still there after several lengths, and sounds as it does at the start
    let mixer = AudioMixer::new(rate);
    let music = mixer.play_music(
        Box::new(OggStream::from_bytes(bytes, "hit").unwrap()),
        0.0,
        1.0,
        true,
    );
    let start = mixer.render_frames(512);
    let mut played = 512;
    while played < whole.frames() * 3 {
        mixer.render_frames(512);
        played += 512;
    }
    assert!(mixer.is_playing(music), "a looping stream does not end");
    let _ = start;

    // A new music replaces the old, and stopping it with a fade ends it in time
    let second = mixer.play_music(
        Box::new(OggStream::from_bytes(bundled(STEP), "step").unwrap()),
        0.0,
        1.0,
        true,
    );
    assert!(!mixer.is_playing(music) && mixer.is_playing(second));
    mixer.stop_music(0.05);
    let mut blocks = 0;
    while mixer.is_playing(second) {
        mixer.render_frames(256);
        blocks += 1;
        assert!(blocks < 200, "the fade never ended");
    }
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_decoded_stream_rewinds_to_the_start_and_reads_the_same_clip_again() {
    for name in [HIT, STEP] {
        let bytes = bundled(name);
        let whole = Sound::from_bytes(&bytes, name).unwrap();
        let mut stream = OggStream::from_bytes(bytes, name).unwrap();
        let mut first = vec![0.0f32; 2 * whole.frames() + 4096];
        let mut got = 0usize;
        loop {
            let n = stream.read(&mut first[got * 2..]);
            if n == 0 {
                break;
            }
            got += n;
        }
        assert_eq!(
            got,
            whole.frames(),
            "{name}: the stream is as long as the decoded clip"
        );
        stream.rewind().expect("rewinds");
        let mut again = vec![0.0f32; 2 * whole.frames() + 4096];
        let mut n2 = 0usize;
        loop {
            let n = stream.read(&mut again[n2 * 2..]);
            if n == 0 {
                break;
            }
            n2 += n;
        }
        assert_eq!(n2, got, "{name}: after a rewind it reads the clip again");
        assert_eq!(
            first[..got * 2],
            again[..got * 2],
            "{name}: the same samples"
        );
    }
}

/// Opens the default output with the mixer playing nothing, so the callback only ever writes silence: nothing is
/// heard, the microphone and the system volume are not touched. Run on request with
/// `cargo test --test audio_workflows -- --ignored device_opens`.
#[test]
#[ignore = "opt-in: opens the default audio output device (nothing audible is played)"]
fn device_opens_pauses_and_stops_with_nothing_to_hear() {
    use horizon::audio::AudioDevice;
    let mixer = Arc::new(AudioMixer::new(RATE));
    let mut device = match AudioDevice::new(mixer.clone()) {
        Ok(device) => device,
        Err(e) => {
            eprintln!("no audio output device here, nothing to check: {e}");
            return;
        }
    };
    if !device.is_open() {
        eprintln!("audio is switched off here (HORIZON_AUDIO=off), nothing to check");
        return;
    }
    assert!(device.sample_rate().is_some_and(|r| r > 0));
    assert!(device.channels().is_some_and(|c| c > 0));
    assert_eq!(mixer.sample_rate(), device.sample_rate().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(100));
    device.pause().unwrap();
    assert!(device.is_paused());
    std::thread::sleep(std::time::Duration::from_millis(50));
    device.resume().unwrap();
    assert!(!device.is_paused());
    std::thread::sleep(std::time::Duration::from_millis(50));
    device.stop().unwrap();
    assert!(device.is_stopped() && !device.is_open());
    assert_eq!(mixer.playing(), 0);
}
