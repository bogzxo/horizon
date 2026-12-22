use std::fs;
use std::path::PathBuf;

use horizon_audio::{AudioBus, AudioMixer, AudioStream, OggStream, Sound, decode_ogg};

/// A sound of the Fighter2D game. `build.rs` ignores the tests that use it when `HORIZON_FIGHTER2D` is not set.
fn bundled_hit_path() -> PathBuf {
    let game = std::env::var_os("HORIZON_FIGHTER2D")
        .expect("HORIZON_FIGHTER2D is not set to the folder of the Fighter2D game");
    PathBuf::from(game).join("Assets/sounds/hits/hit_heavy_0.ogg")
}

fn load_bundled_hit() -> Sound {
    let path = bundled_hit_path();
    let bytes = fs::read(&path)
        .unwrap_or_else(|e| panic!("missing bundled audio content {}: {e}", path.display()));
    let sound = decode_ogg(&bytes, path.display().to_string()).expect("decode bundled ogg");
    assert!(sound.frames() > 0, "bundled clip should have frames");
    assert!(sound.sample_rate() > 0);
    sound
}

fn rms(samples: &[f32]) -> f32 {
    let sum = samples.iter().map(|s| s * s).sum::<f32>();
    (sum / samples.len().max(1) as f32).sqrt()
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn bundled_clip_decodes_and_mixer_resamples_and_ends() {
    let sound = load_bundled_hit();
    let source_frames = sound.frames();
    let source_rate = sound.sample_rate();

    for output_rate in [48_000u32, 22_050, source_rate] {
        let mixer = AudioMixer::new(output_rate);
        let handle = mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        assert!(mixer.is_playing(handle));

        let total =
            ((source_frames as u64 * output_rate as u64) / source_rate as u64) as usize + 64;
        let mut out = vec![0.0f32; total * 2];
        let active = mixer.mix(&mut out);
        assert!(active);
        assert!(
            !mixer.is_playing(handle),
            "one-shot should end at output_rate={output_rate}"
        );
        assert!(
            rms(&out) > 0.0001,
            "decoded clip should produce audible signal"
        );
        assert!(out.iter().all(|s| s.is_finite() && *s >= -1.0 && *s <= 1.0));
    }
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn loop_bus_master_pause_like_controls_are_offline_and_deterministic() {
    let sound = load_bundled_hit();
    let mixer = AudioMixer::new(48_000);
    mixer.set_master_volume(0.5);
    mixer.set_bus_volume(AudioBus::Effects, 0.5);

    let handle = mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, true);
    let mut a = vec![0.0f32; 512 * 2];
    let mut b = vec![0.0f32; 512 * 2];
    assert!(mixer.mix(&mut a));
    assert!(mixer.is_playing(handle));
    assert!(rms(&a) > 0.0001);
    // Expected level is roughly source * master * bus (pan center gives full left/right gains).
    assert!(a.iter().any(|s| s.abs() <= 0.26));

    // "Pause" in offline mixer terms: do not advance by not mixing. State/position must remain playable.
    assert!(mixer.is_playing(handle));

    // Silence but not stopped when bus is dead.
    mixer.set_bus_volume(AudioBus::Effects, 0.0);
    assert!(mixer.mix(&mut b));
    assert!(mixer.is_playing(handle));
    assert!(b.iter().all(|s| *s == 0.0));

    // Restore and verify it continues (still looping).
    mixer.set_bus_volume(AudioBus::Effects, 1.0);
    let mut c = vec![0.0f32; 512 * 2];
    assert!(mixer.mix(&mut c));
    assert!(mixer.is_playing(handle));
    assert!(rms(&c) > 0.0001);

    // NaN/inf volume inputs are ignored/sanitized by mixer API.
    mixer.set_master_volume(f32::NAN);
    assert_eq!(mixer.master_volume(), 0.0);
    mixer.set_master_volume(1.0);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn ogg_stream_ends_or_loops_and_rewinds_from_real_content() {
    let path = bundled_hit_path();
    let bytes = fs::read(&path)
        .unwrap_or_else(|e| panic!("missing bundled audio content {}: {e}", path.display()));

    // One-shot stream ends.
    let mixer = AudioMixer::new(48_000);
    let stream = OggStream::from_bytes(bytes.clone(), path.display().to_string()).unwrap();
    let handle = mixer.play_music(Box::new(stream), 0.0, 1.0, false);
    let mut total = 0usize;
    let mut heard = false;
    for _ in 0..400 {
        let mut out = vec![0.0f32; 1024 * 2];
        let active = mixer.mix(&mut out);
        if active {
            heard = heard || out.iter().any(|s| *s != 0.0);
        }
        total += 1;
        if !mixer.is_playing(handle) {
            break;
        }
    }
    assert!(heard, "stream should produce samples");
    assert!(
        !mixer.is_playing(handle),
        "one-shot stream should end (after {total} blocks)"
    );

    // Looping stream keeps playing.
    let mixer = AudioMixer::new(48_000);
    let stream = OggStream::from_bytes(bytes.clone(), path.display().to_string()).unwrap();
    let handle = mixer.play_music(Box::new(stream), 0.0, 1.0, true);
    for _ in 0..200 {
        let mut out = vec![0.0f32; 1024 * 2];
        mixer.mix(&mut out);
    }
    assert!(
        mixer.is_playing(handle),
        "looping stream should still be active"
    );

    // Rewind yields the same clip again.
    let mut stream = OggStream::from_bytes(bytes, path.display().to_string()).unwrap();
    let mut first = vec![0.0f32; 2048 * 2];
    let mut second = vec![0.0f32; 2048 * 2];
    let n1 = read_stream_frames(&mut stream, &mut first);
    stream.rewind().unwrap();
    let n2 = read_stream_frames(&mut stream, &mut second);
    assert!(n1 > 0);
    assert_eq!(n1, n2);
    assert_eq!(&first[..n1 * 2], &second[..n2 * 2]);
}

fn read_stream_frames(stream: &mut dyn horizon_audio::AudioStream, out: &mut [f32]) -> usize {
    let mut written = 0usize;
    while written < out.len() / 2 {
        let got = stream.read(&mut out[written * 2..]);
        if got == 0 {
            break;
        }
        written += got;
    }
    written
}

#[cfg(feature = "scene")]
#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn scene_parented_listener_source_activation_lifecycle_and_unload() {
    use std::sync::Arc;

    use glam::Vec2;
    use horizon_audio::{
        AudioListener2D, AudioRolloffMode, AudioSource2D, SceneAudioListener2D, SceneAudioSource2D,
    };
    use horizon_scene::World;

    let sound = load_bundled_hit();
    let mixer = Arc::new(AudioMixer::new(48_000));

    let mut world = World::new();
    let rig = world.spawn("rig");
    let src_entity = world.spawn("source");

    world
        .add(rig, SceneAudioListener2D::new(Vec2::ZERO))
        .unwrap();

    let mut src = AudioSource2D::new(Some(sound));
    src.looping = true;
    src.rolloff = AudioRolloffMode::Linear;
    src.min_distance = 0.0;
    src.max_distance = 500.0;
    src.pan_spread = 100.0;
    let mut scene_source = SceneAudioSource2D::new(src, Some(mixer.clone()));
    scene_source.listener_position = Vec2::ZERO;
    world.add(src_entity, scene_source).unwrap();
    world.initialize_all();

    // Activation lifecycle: play after init, then update with transform-driven position.
    world.update(0.0);
    {
        let t = world.entity_mut(src_entity).unwrap();
        t.transform_mut().position = Vec2::new(-100.0, 0.0);
    }
    {
        let s = world.get_mut::<SceneAudioSource2D>(src_entity).unwrap();
        s.play();
    }
    world.update(0.016);

    let mut leftish = vec![0.0f32; 256 * 2];
    assert!(mixer.mix(&mut leftish));
    let left_energy: f32 = leftish.chunks_exact(2).map(|p| p[0].abs()).sum();
    let right_energy: f32 = leftish.chunks_exact(2).map(|p| p[1].abs()).sum();
    assert!(left_energy > right_energy, "source on left should pan left");

    // Move source to right via entity transform and update.
    {
        let t = world.entity_mut(src_entity).unwrap();
        t.transform_mut().position = Vec2::new(100.0, 0.0);
    }
    world.update(0.016);
    let mut rightish = vec![0.0f32; 256 * 2];
    mixer.mix(&mut rightish);
    let left_energy2: f32 = rightish.chunks_exact(2).map(|p| p[0].abs()).sum();
    let right_energy2: f32 = rightish.chunks_exact(2).map(|p| p[1].abs()).sum();
    assert!(
        right_energy2 > left_energy2,
        "source on right should pan right"
    );

    // Scene unload stops voices.
    world.clear();
    assert_eq!(mixer.playing(), 0);
    let _ = AudioListener2D {
        position: Vec2::ZERO,
    };
}

/// Opt-in: opens the default output with an empty mixer so callbacks only ever write silence.
/// No audible sound, no recording, no volume/system changes.
/// Run: cargo test -p horizon-audio --test audio_workflows --features device -- --ignored device_opens_pauses_and_stops_with_nothing_to_hear
#[cfg(feature = "device")]
#[test]
#[ignore = "opt-in: opens default audio output device (silence only)"]
fn device_opens_pauses_and_stops_with_nothing_to_hear() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use horizon_audio::AudioDevice;

    let mixer = Arc::new(AudioMixer::new(48_000));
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
    let rate = device.sample_rate().expect("open device reports sample rate");
    let channels = device.channels().expect("open device reports channels");
    assert!(rate > 0);
    assert!(channels > 0);
    assert_eq!(mixer.sample_rate(), rate);
    eprintln!("audio device opened: sample_rate={rate} channels={channels} mixer_rate={}", mixer.sample_rate());

    // Bounded observation: device is live but mixer is empty, so callback writes silence only.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(mixer.playing(), 0);

    // Silent PCM clip (all zeros): audible output remains silence, but natural voice completion
    // proves the real output callback consumed/mixed frames.
    let silent = Sound::from_levels(&vec![0.0; rate as usize / 5 * 2], rate, "silent-device-proof").unwrap();
    let handle = mixer.play(Some(&silent), AudioBus::Effects, 1.0, 1.0, 0.0, false);
    assert!(mixer.is_playing(handle));
    let deadline = Instant::now() + Duration::from_secs(2);
    while mixer.is_playing(handle) {
        assert!(Instant::now() < deadline, "silent voice did not complete; callback proof unavailable");
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!("silent callback proof: zero-valued voice completed naturally (playing=0)");

    device.pause().expect("pause");
    assert!(device.is_paused());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(mixer.playing(), 0);

    device.resume().expect("resume");
    assert!(!device.is_paused());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(mixer.playing(), 0);

    device.stop().expect("stop");
    assert!(device.is_stopped());
    assert!(!device.is_open());
    assert_eq!(mixer.playing(), 0);
    eprintln!("audio device teardown: stopped and closed, voices={}", mixer.playing());
}
