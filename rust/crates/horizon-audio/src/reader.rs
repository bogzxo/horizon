//! Reads streams ahead. Taking a block of music apart needs a few milliseconds and memory, and a stream that begins again
//! reads its headers once more, which is much for a thread that has about 10 ms to bring the next samples. So a thread of its own
//! has the next block ready long before it is needed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use crate::AudioStream;

/// How much of a stream is read at once.
pub(crate) const STREAM_FRAMES: usize = 8192;
/// How many starts of a looping stream are remembered.
pub(crate) const WRAPS: usize = 64;

/// A stream that is read by one thread and played by another.
pub(crate) struct Ahead {
    reader: Mutex<Reader>,
    looping: AtomicBool,
}

impl Ahead {
    pub fn new(stream: Box<dyn AudioStream + Send>) -> Self {
        Self { reader: Mutex::new(Reader::new(stream)), looping: AtomicBool::new(false) }
    }

    pub fn set_looping(&self, looping: bool) {
        self.looping.store(looping, Ordering::Relaxed);
    }

    /// Reads the next block, unless it is there already or the stream has ended.
    #[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
    pub fn read(&self) {
        let mut reader = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        if !reader.ready && !reader.ended {
            reader.read(self.looping.load(Ordering::Relaxed));
        }
    }

    /// The next block, from another place when the stream is to go there. Where nobody has read it yet it is read now, which is
    /// how it goes without a thread that reads ahead. None while that thread is just reading it.
    pub fn next(&self, seek: &mut Option<f64>) -> Option<MutexGuard<'_, Reader>> {
        let mut reader = match self.reader.try_lock() {
            Ok(reader) => reader,
            Err(TryLockError::Poisoned(reader)) => reader.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        if let Some(seconds) = seek.take() {
            // What was read ahead is from before the move.
            (reader.seek, reader.ready) = (Some(seconds), false);
        }
        if !reader.ready {
            reader.read(self.looping.load(Ordering::Relaxed));
        }
        reader.ready = false;
        Some(reader)
    }
}

/// A stream and the next block of it. The first frame of a block is the last one of the block before, so that a
/// voice at another pitch goes from one to the next without a step.
pub(crate) struct Reader {
    stream: Box<dyn AudioStream + Send>,
    pub samples: Vec<f32>,
    pub frames: usize,
    /// Where in the block the stream begins again.
    pub starts: Vec<usize>,
    pub ended: bool,
    /// It couldn't go where it was to, and went back to its start.
    pub from_start: bool,
    /// Whether the block has been read and not been played yet.
    pub ready: bool,
    /// Where it is to go before it is read again, in seconds.
    pub seek: Option<f64>,
}

impl Reader {
    fn new(stream: Box<dyn AudioStream + Send>) -> Self {
        Self {
            stream,
            samples: vec![0.0; (STREAM_FRAMES + 1) * 2],
            frames: 1,
            starts: Vec::with_capacity(WRAPS),
            ended: false,
            from_start: false,
            ready: false,
            seek: None,
        }
    }

    fn read(&mut self, looping: bool) {
        self.ready = true;
        (self.frames, self.ended, self.from_start) = (1, false, false);
        self.starts.clear();
        if let Some(seconds) = self.seek.take()
            && self.stream.seek(seconds).is_err()
        {
            self.ended = self.stream.rewind().is_err();
            self.from_start = !self.ended;
        }
        let mut rewound_empty = false;
        while self.frames <= STREAM_FRAMES && !self.ended {
            let got = self.stream.read(&mut self.samples[self.frames * 2..]).min(STREAM_FRAMES + 1 - self.frames);
            if got > 0 {
                self.frames += got;
                rewound_empty = false;
            } else if looping && !rewound_empty {
                self.ended = self.stream.rewind().is_err();
                if !self.ended {
                    rewound_empty = true;
                    self.starts.push(self.frames);
                }
            } else {
                self.ended = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, ThreadId};

    use super::*;
    use crate::{AudioError, AudioMixer};

    /// Counts its frames up, and says who has read it.
    struct Counting {
        at: usize,
        length: usize,
        by: Arc<Mutex<Vec<ThreadId>>>,
        /// Tells that it is being read, and waits until it may go on.
        gate: Option<(Sender<()>, Receiver<()>)>,
    }

    impl AudioStream for Counting {
        fn sample_rate(&self) -> u32 {
            48_000
        }
        fn read(&mut self, out: &mut [f32]) -> usize {
            self.by.lock().unwrap().push(thread::current().id());
            if let Some((begun, go_on)) = self.gate.take() {
                begun.send(()).unwrap();
                go_on.recv().unwrap();
            }
            let frames = (out.len() / 2).min(self.length - self.at);
            for pair in out[..frames * 2].chunks_exact_mut(2) {
                pair.fill(level(self.at));
                self.at += 1;
            }
            frames
        }
        fn rewind(&mut self) -> Result<(), AudioError> {
            self.at = 0;
            Ok(())
        }
    }

    fn level(frame: usize) -> f32 {
        (frame % 100) as f32 / 128.0
    }

    #[test]
    fn music_that_is_read_ahead_goes_on_without_a_gap() {
        let by = Arc::new(Mutex::new(vec![]));
        let mixer = AudioMixer::new(48_000);
        let length = STREAM_FRAMES + 1_000;
        mixer.play_music(Box::new(Counting { at: 0, length, by: by.clone(), gate: None }), 0.0, 1.0, true);
        thread::scope(|scope| {
            let (played, plays) = channel::<()>();
            let (ready, reads) = channel();
            let mixer = &mixer;
            scope.spawn(move || {
                while plays.recv().is_ok() {
                    mixer.read_ahead();
                    ready.send(()).unwrap();
                }
            });
            // More than three blocks, and twice from the start again.
            for block in 0..60 {
                played.send(()).unwrap();
                reads.recv().unwrap();
                for (at, pair) in mixer.render_frames(480).chunks_exact(2).enumerate() {
                    let frame = (block * 480 + at) % length;
                    assert_eq!(pair, [level(frame); 2], "frame {frame} of block {block}");
                }
            }
        });
        assert!(!by.lock().unwrap().contains(&thread::current().id()), "the thread that mixes has read nothing itself");
    }

    #[test]
    fn mixing_goes_on_while_music_is_being_read() {
        let (begun, begins) = channel();
        let (go_on, goes_on) = channel();
        let stream = Counting { at: 0, length: 48_000, by: Default::default(), gate: Some((begun, goes_on)) };
        let mixer = AudioMixer::new(48_000);
        let music = mixer.play_music(Box::new(stream), 0.0, 1.0, false);
        // The voice gets its stream before the other thread comes.
        thread::scope(|scope| {
            scope.spawn(|| mixer.read_ahead());
            begins.recv().unwrap();
            assert!(mixer.render_frames(480).iter().all(|level| *level == 0.0));
            assert!(mixer.is_playing(music));
            go_on.send(()).unwrap();
        });
        let block = mixer.render_frames(480);
        assert!(block.chunks_exact(2).enumerate().all(|(at, pair)| pair == [level(at); 2]), "nothing of it is left out");
    }
}
