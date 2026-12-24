use horizon_audio::{AudioBus, AudioMixer, AudioStream, Sound, SoundHandle, decode_wav};

fn flat(level: f32, frames: usize, rate: u32) -> Sound {
    let mut samples = vec![0.0f32; frames * 2];
    samples.fill(level);
    Sound::from_levels(&samples, rate, "").unwrap()
}

#[test]
fn a_sound_comes_out_at_its_volume_on_its_bus() {
    let mixer = AudioMixer::new(100);
    mixer.set_bus_volume(AudioBus::Effects, 0.5);
    let sound = flat(0.8, 100, 100);
    mixer.play(Some(&sound), AudioBus::Effects, 0.5, 1.0, 0.0, false);

    let mut output = [0.0f32; 20];
    mixer.mix(&mut output);

    let expected = 0.8 * 0.5 * 0.5;
    assert!((output[0] - expected).abs() < 0.001, "got {}", output[0]);
    assert!((output[1] - output[0]).abs() < 0.001);
}

#[test]
fn a_sound_ends_when_it_ends_unless_it_loops() {
    let mixer = AudioMixer::new(100);
    let once = mixer.play(
        Some(&flat(0.5, 10, 100)),
        AudioBus::Effects,
        1.0,
        1.0,
        0.0,
        false,
    );
    let looped = mixer.play(
        Some(&flat(0.25, 10, 100)),
        AudioBus::Effects,
        1.0,
        1.0,
        0.0,
        true,
    );

    let mut output = [0.0f32; 2 * 30];
    mixer.mix(&mut output);

    assert!(!mixer.is_playing(once));
    assert!(mixer.is_playing(looped));
    assert!((output[0] - 0.75).abs() < 0.01);
    assert!((output[2 * 25] - 0.25).abs() < 0.01);
}

#[test]
fn pitch_plays_it_quicker() {
    let mixer = AudioMixer::new(100);
    let quick = mixer.play(
        Some(&flat(0.5, 20, 100)),
        AudioBus::Effects,
        1.0,
        2.0,
        0.0,
        false,
    );
    mixer.mix(&mut [0.0f32; 2 * 11]);
    assert!(!mixer.is_playing(quick));
}

#[test]
fn pan_puts_it_on_one_side() {
    let mixer = AudioMixer::new(100);
    mixer.play(
        Some(&flat(0.5, 100, 100)),
        AudioBus::Effects,
        1.0,
        1.0,
        -1.0,
        false,
    );
    let mut output = [0.0f32; 4];
    mixer.mix(&mut output);
    assert!((output[0] - 0.5).abs() < 0.001);
    assert!((output[1] - 0.0).abs() < 0.001);
}

#[test]
fn a_sound_played_too_often_takes_over_its_own_oldest() {
    let mixer = AudioMixer::new(100);
    let mut hit = flat(0.1, 100, 100);
    hit.set_max_playing(2);

    let first = mixer.play(Some(&hit), AudioBus::Effects, 1.0, 1.0, 0.0, false);
    mixer.play(Some(&hit), AudioBus::Effects, 1.0, 1.0, 0.0, false);
    mixer.play(Some(&hit), AudioBus::Effects, 1.0, 1.0, 0.0, false);

    assert_eq!(mixer.playing(), 2);
    assert!(!mixer.is_playing(first));
}

#[test]
fn a_fade_gets_to_silence_and_stops() {
    let mixer = AudioMixer::new(100);
    let sound = mixer.play(
        Some(&flat(0.5, 100, 100)),
        AudioBus::Effects,
        1.0,
        1.0,
        0.0,
        true,
    );
    mixer.stop(sound, 0.1);

    let mut output = [0.0f32; 2 * 20];
    mixer.mix(&mut output);

    assert!(!mixer.is_playing(sound));
    assert!(output[2 * 5].abs() < output[0].abs());
}

#[test]
fn music_streams_and_loops() {
    struct CountingStream {
        length: usize,
        left: usize,
        rewound: usize,
    }
    impl CountingStream {
        fn new(frames: usize) -> Self {
            Self {
                length: frames,
                left: frames,
                rewound: 0,
            }
        }
    }
    impl AudioStream for CountingStream {
        fn sample_rate(&self) -> u32 {
            100
        }
        fn read(&mut self, out: &mut [f32]) -> usize {
            let count = (self.left).min(out.len() / 2);
            for i in 0..count * 2 {
                out[i] = 0.5;
            }
            self.left -= count;
            count
        }
        fn rewind(&mut self) -> Result<(), horizon_audio::AudioError> {
            self.left = self.length;
            self.rewound += 1;
            Ok(())
        }
    }

    let mixer = AudioMixer::new(100);
    let stream = CountingStream::new(30);
    let music = mixer.play_music(Box::new(stream), 0.0, 1.0, true);

    let mut output = [0.0f32; 2 * 100];
    mixer.mix(&mut output);

    assert!(mixer.is_playing(music));
    // After 100 frames mixed from a 30-frame looping stream, it must have rewound.
    // We can't see rewound count through Box, but playback continuing + non-silence proves loop.
    assert!((output[2 * 40] - 0.5).abs() < 0.01);
}

#[test]
fn a_wave_file_reads_the_way_it_was_written() {
    // 16-bit mono PCM at 8000 Hz, 3 samples: max, 0, min.
    let mut bytes = Vec::new();
    let samples: [i16; 3] = [i16::MAX, 0, i16::MIN];
    let data_len = (samples.len() * 2) as u32;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36u32 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&8000u32.to_le_bytes()); // sample rate
    bytes.extend_from_slice(&(8000u32 * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }

    let sound = decode_wav(&bytes, "test.wav").unwrap();
    assert_eq!(sound.sample_rate(), 8000);
    assert_eq!(sound.frames(), 3);
    assert!((sound.level(0) - 1.0).abs() < 0.001);
    assert_eq!(sound.samples()[0], sound.samples()[1]); // mono duplicated to stereo
    assert!((sound.level(4) + 1.0).abs() < 0.001);
}

#[test]
fn clamp_output_handles_nan_inf_and_out_of_range() {
    let mut buffer = vec![
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        2.5,
        -3.25,
        0.5,
        -0.75,
        0.0,
    ];
    horizon_audio::clamp_output(&mut buffer);
    assert_eq!(buffer[0], 0.0);
    assert_eq!(buffer[1], 1.0);
    assert_eq!(buffer[2], -1.0);
    assert_eq!(buffer[3], 1.0);
    assert_eq!(buffer[4], -1.0);
    assert_eq!(buffer[5], 0.5);
    assert_eq!(buffer[6], -0.75);
    assert_eq!(buffer[7], 0.0);
}

#[test]
fn mix_returns_false_when_silent_and_true_when_active() {
    let mixer = AudioMixer::new(100);
    let mut output = [5.0f32; 16];
    assert!(!mixer.mix(&mut output));
    assert!(output.iter().all(|s| *s == 0.0));

    mixer.set_master_volume(0.5);
    mixer.set_bus_volume(AudioBus::Effects, 0.5);
    assert!((mixer.master_volume() - 0.5).abs() < 0.001);
    assert!((mixer.volume_of(AudioBus::Effects) - 0.5).abs() < 0.001);

    mixer.play(
        Some(&flat(0.8, 8, 100)),
        AudioBus::Effects,
        1.0,
        1.0,
        0.0,
        false,
    );
    assert!(mixer.mix(&mut output));
    assert!(output[0] > 0.0);
}

#[test]
fn stream_plays_final_buffered_frame_before_release() {
    struct FixedFrames {
        frames: Vec<f32>,
        pos: usize,
        rate: u32,
    }
    impl AudioStream for FixedFrames {
        fn sample_rate(&self) -> u32 {
            self.rate
        }
        fn read(&mut self, out: &mut [f32]) -> usize {
            let available = (self.frames.len() - self.pos) / 2;
            let count = available.min(out.len() / 2);
            if count == 0 {
                return 0;
            }
            out[..count * 2].copy_from_slice(&self.frames[self.pos..self.pos + count * 2]);
            self.pos += count * 2;
            count
        }
        fn rewind(&mut self) -> Result<(), horizon_audio::AudioError> {
            self.pos = 0;
            Ok(())
        }
    }

    let mixer = AudioMixer::new(100);
    let stream = FixedFrames {
        frames: vec![0.2, -0.2, 0.5, -0.5, 0.8, -0.8],
        pos: 0,
        rate: 100,
    };
    let handle = mixer.play_music(Box::new(stream), 0.0, 1.0, false);

    let mut output = [0.0f32; 2 * 5];
    let active = mixer.mix(&mut output);

    assert!(active);
    assert!(!mixer.is_playing(handle));
    assert!((output[0] - 0.2).abs() < 0.001);
    assert!((output[1] + 0.2).abs() < 0.001);
    assert!((output[2] - 0.5).abs() < 0.001);
    assert!((output[3] + 0.5).abs() < 0.001);
    assert!((output[4] - 0.8).abs() < 0.001);
    assert!((output[5] + 0.8).abs() < 0.001);
    assert_eq!(output[6], 0.0);
    assert_eq!(output[7], 0.0);
}

#[test]
fn empty_looping_stream_does_not_hang() {
    struct Empty;
    impl AudioStream for Empty {
        fn sample_rate(&self) -> u32 {
            100
        }
        fn read(&mut self, _out: &mut [f32]) -> usize {
            0
        }
        fn rewind(&mut self) -> Result<(), horizon_audio::AudioError> {
            Ok(())
        }
    }

    let mixer = AudioMixer::new(100);
    let handle = mixer.play_music(Box::new(Empty), 0.0, 1.0, true);
    let mut output = [0.0f32; 2 * 8];
    mixer.mix(&mut output);
    assert!(!mixer.is_playing(handle));
    assert!(output.iter().all(|s| *s == 0.0));
}

#[test]
fn high_pitch_looping_wraps_without_panic() {
    let mixer = AudioMixer::new(100);
    let sound = Sound::from_levels(&[0.1, -0.1, 0.2, -0.2], 100, "").unwrap(); // 2 frames
    let handle = mixer.play(Some(&sound), AudioBus::Effects, 1.0, 16.25, 0.0, true);

    let mut output = [0.0f32; 2 * 64];
    let active = mixer.mix(&mut output);

    assert!(active);
    assert!(mixer.is_playing(handle));
    assert!(output.iter().all(|s| s.is_finite()));
    assert!(output.iter().all(|s| *s >= -1.0 && *s <= 1.0));
}

#[test]
fn non_finite_pitch_falls_back_safely() {
    let mixer = AudioMixer::new(100);
    let sound = flat(0.25, 32, 100);
    let h_nan = mixer.play(Some(&sound), AudioBus::Effects, 1.0, f32::NAN, 0.0, true);
    let h_inf = mixer.play(
        Some(&sound),
        AudioBus::Effects,
        1.0,
        f32::INFINITY,
        0.0,
        true,
    );
    let h_ninf = mixer.play(
        Some(&sound),
        AudioBus::Effects,
        1.0,
        f32::NEG_INFINITY,
        0.0,
        true,
    );

    let mut out = vec![0.0f32; 2 * 16];
    let active = mixer.mix(&mut out);
    assert!(active);
    assert!(mixer.is_playing(h_nan));
    assert!(mixer.is_playing(h_inf));
    assert!(mixer.is_playing(h_ninf));
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(out.iter().any(|s| *s != 0.0));

    mixer.set_pitch(h_nan, f32::NAN);
    mixer.set_pitch(h_inf, f32::INFINITY);
    mixer.set_pitch(h_ninf, f32::NEG_INFINITY);
    let mut out2 = vec![0.0f32; 2 * 16];
    assert!(mixer.mix(&mut out2));
    assert!(out2.iter().all(|s| s.is_finite()));
    assert!(out2.iter().any(|s| *s != 0.0));
}

#[test]
fn stream_decode_does_not_hold_mixer_lock() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    struct BlockingStream {
        entered: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
        disposed: Arc<AtomicBool>,
    }
    impl AudioStream for BlockingStream {
        fn sample_rate(&self) -> u32 {
            100
        }
        fn read(&mut self, _out: &mut [f32]) -> usize {
            self.entered.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.release.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            0
        }
        fn rewind(&mut self) -> Result<(), horizon_audio::AudioError> {
            Ok(())
        }
    }
    impl Drop for BlockingStream {
        fn drop(&mut self) {
            self.disposed.store(true, Ordering::Release);
        }
    }

    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let mixer = Arc::new(AudioMixer::new(100));
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let disposed = Arc::new(AtomicBool::new(false));
    let _guard = ReleaseOnDrop(release.clone());

    mixer.play_music(
        Box::new(BlockingStream {
            entered: entered.clone(),
            release: release.clone(),
            disposed: disposed.clone(),
        }),
        0.0,
        1.0,
        false,
    );

    let mixer_thread = mixer.clone();
    let done = Arc::new(AtomicBool::new(false));
    let done_thread = done.clone();
    let handle = thread::spawn(move || {
        let mut out = vec![0.0f32; 2 * 8];
        mixer_thread.mix(&mut out);
        done_thread.store(true, Ordering::Release);
    });

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    while !entered.load(Ordering::Acquire) && Instant::now() < wait_deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert!(entered.load(Ordering::Acquire), "stream.read was not entered");

    // Must not deadlock while stream.read is blocked outside the mixer lock.
    let sfx = mixer.play(Some(&flat(0.2, 8, 100)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
    assert!(sfx != SoundHandle::NONE);
    let _ = mixer.is_playing(sfx);
    mixer.stop_all();

    release.store(true, Ordering::Release);
    handle.join().unwrap();
    assert!(done.load(Ordering::Acquire));
    // The game throws it away with its next call, the thread that mixes has no time for that.
    assert_eq!(mixer.playing(), 0);
    assert!(
        disposed.load(Ordering::Acquire),
        "stream must be disposed after stop_all while decoding"
    );
}

fn wav_header(fmt_chunk_size: u32, data_chunk_size: u32, bits: u16, format: u16) -> Vec<u8> {
    let mut b = vec![0u8; 44];
    b[0..4].copy_from_slice(b"RIFF");
    let riff_size = 4u32
        .saturating_add(8u32.saturating_add(fmt_chunk_size))
        .saturating_add(8u32.saturating_add(data_chunk_size));
    b[4..8].copy_from_slice(&riff_size.to_le_bytes());
    b[8..12].copy_from_slice(b"WAVE");
    b[12..16].copy_from_slice(b"fmt ");
    b[16..20].copy_from_slice(&fmt_chunk_size.to_le_bytes());
    b[20..22].copy_from_slice(&format.to_le_bytes());
    b[22..24].copy_from_slice(&1u16.to_le_bytes());
    b[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    b[28..32].copy_from_slice(&(44_100u32 * 2).to_le_bytes());
    b[32..34].copy_from_slice(&2u16.to_le_bytes());
    b[34..36].copy_from_slice(&bits.to_le_bytes());
    b[36..40].copy_from_slice(b"data");
    b[40..44].copy_from_slice(&data_chunk_size.to_le_bytes());
    b
}

#[test]
fn wav_rejects_overflowing_or_truncated_chunk_size() {
    for bad in [0x7FFF_FFFFu32, 0xFFFF_FFFFu32, 9999u32] {
        let mut bytes = vec![0u8; 24];
        bytes[0..4].copy_from_slice(b"RIFF");
        bytes[4..8].copy_from_slice(&16u32.to_le_bytes());
        bytes[8..12].copy_from_slice(b"WAVE");
        bytes[12..16].copy_from_slice(b"fmt ");
        bytes[16..20].copy_from_slice(&bad.to_le_bytes());
        let err = decode_wav(&bytes, "bad.wav").unwrap_err();
        let msg = err.to_string().to_lowercase();
        assert!(
            msg.contains("chunk") || msg.contains("larger") || msg.contains("invalid"),
            "unexpected error for chunk size {bad:#x}: {msg}"
        );
    }
}

#[test]
fn wav_rejects_unsupported_bit_depth() {
    let mut bytes = wav_header(16, 4, 12, 1);
    bytes.extend_from_slice(&[0u8; 4]);
    let err = decode_wav(&bytes, "12bit.wav").unwrap_err();
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("bit") || msg.contains("unsupported"),
        "unexpected error: {msg}"
    );
}

#[test]
fn wav_rejects_missing_or_bad_header_and_empty_format() {
    assert!(decode_wav(b"NOTRIFF", "short.wav").is_err());
    let mut bad = wav_header(16, 0, 16, 1);
    bad[0..4].copy_from_slice(b"NOPE");
    assert!(decode_wav(&bad, "bad_magic.wav").is_err());
    // Valid header with empty data chunk.
    let empty_data = wav_header(16, 0, 16, 1);
    assert!(decode_wav(&empty_data, "empty.wav").is_err());
}
