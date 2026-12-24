//! Keeps the sound on the output the system plays on. An output goes away when its plug is pulled, when the computer
//! sleeps or when its driver starts again, and a stream on it would stay silent for ever. So a thread of its own holds the
//! stream, opens another when it is gone and moves over when the system has chosen another output.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::flow::Counts;
use crate::{AudioError, AudioMixer};

/// How often the thread wakes.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    /// While no output is open. Sounds go on unheard meanwhile, so that they don't all start at once when it is back.
    pub unheard: Duration,
    /// While one is open, to see whether it is still the right one. Also the time between two tries to open one.
    pub check: Duration,
}

impl Pace {
    #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
    pub const USUAL: Self = Self { unheard: Duration::from_millis(50), check: Duration::from_secs(2) };
}

/// A stream that should play and asks for nothing during this many checks has stopped without saying so.
const STILL: u32 = 2;

pub(crate) enum Order {
    Pause,
    Resume,
    Lost(u64),
    /// Opens it again at once, because it is wanted in another way.
    Again,
    Stop,
}

/// Tells the thread that the stream it was made for is gone.
#[derive(Clone)]
pub(crate) struct Lost {
    turn: u64,
    orders: Sender<Order>,
}

impl Lost {
    pub fn tell(&self) {
        _ = self.orders.send(Order::Lost(self.turn));
    }
}

/// The outputs of the system. A test has its own.
pub(crate) trait Outputs: Send + 'static {
    type Stream;
    /// The name of the one the system plays on now.
    fn chosen(&mut self) -> Option<String>;
    /// Opens it. Gives the stream, its sample rate and its channels.
    fn open(&mut self, lost: Lost, facts: &Arc<Facts>) -> Result<(Self::Stream, u32, u16), AudioError>;
    fn play(&mut self, stream: &Self::Stream, plays: bool) -> Result<(), AudioError>;
}

/// What the thread tells the rest.
#[derive(Default)]
pub(crate) struct Facts {
    open: AtomicBool,
    rate: AtomicU32,
    channels: AtomicU16,
    /// How often a stream has asked for samples.
    asked: AtomicU64,
    /// How many milliseconds the output should hold, or none for as few as it can.
    pub reserve: AtomicU32,
    pub counts: Arc<Counts>,
}

impl Facts {
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub fn rate(&self) -> Option<u32> {
        self.is_open().then(|| self.rate.load(Ordering::Acquire))
    }

    pub fn channels(&self) -> Option<u16> {
        self.is_open().then(|| self.channels.load(Ordering::Acquire))
    }

    pub fn note_asked(&self) {
        self.asked.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) struct Keeper {
    pub facts: Arc<Facts>,
    orders: Sender<Order>,
    thread: Option<JoinHandle<()>>,
}

impl Keeper {
    /// Also says how the first try went. The thread goes on trying either way.
    pub fn start(outputs: impl Outputs, mixer: Arc<AudioMixer>, pace: Pace) -> (Self, Result<(), AudioError>) {
        let ((orders, taken), (said, first)) = (channel(), channel());
        let facts = Arc::<Facts>::default();
        let (own_orders, own_facts) = (orders.clone(), facts.clone());
        let work = move || keep(outputs, &mixer, &own_facts, &taken, &own_orders, &said, pace);
        let gone = |why: String| AudioError::Device(format!("the thread of the sound output: {why}"));
        let (thread, first) = match std::thread::Builder::new().name("sound output".into()).spawn(work) {
            Ok(thread) => (Some(thread), first.recv().unwrap_or_else(|why| Err(gone(why.to_string())))),
            Err(why) => (None, Err(gone(why.to_string()))),
        };
        (Self { facts, orders, thread }, first)
    }

    pub fn play(&self, plays: bool) {
        _ = self.orders.send(if plays { Order::Resume } else { Order::Pause });
    }

    pub fn hold(&self, reserve: u32) {
        if self.facts.reserve.swap(reserve, Ordering::Relaxed) != reserve {
            _ = self.orders.send(Order::Again);
        }
    }

    pub fn stop(&mut self) {
        _ = self.orders.send(Order::Stop);
        if let Some(thread) = self.thread.take() {
            _ = thread.join();
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop();
    }
}

fn keep<O: Outputs>(
    mut outputs: O,
    mixer: &AudioMixer,
    facts: &Arc<Facts>,
    orders: &Receiver<Order>,
    own: &Sender<Order>,
    first: &Sender<Result<(), AudioError>>,
    pace: Pace,
) {
    let mut held: Option<(O::Stream, Option<String>)> = None;
    let (mut turn, mut plays) = (0, true);
    let (mut asked, mut still) = (0, 0);
    let mut next_try = Instant::now();
    let mut mixed_until = next_try;
    let mut unheard = vec![];
    loop {
        if held.is_none() && Instant::now() >= next_try {
            turn += 1;
            next_try = Instant::now() + pace.check;
            // Asked before it is opened, so a change in between is seen at the next check.
            let name = outputs.chosen();
            let opened =
                outputs.open(Lost { turn, orders: own.clone() }, facts).and_then(|(stream, rate, channels)| {
                    outputs.play(&stream, plays)?;
                    Ok((stream, rate, channels))
                });
            // Only the first answer is waited for.
            _ = first.send(match opened {
                Ok((stream, rate, channels)) => {
                    facts.rate.store(rate, Ordering::Release);
                    facts.channels.store(channels, Ordering::Release);
                    facts.open.store(true, Ordering::Release);
                    held = Some((stream, name));
                    still = 0;
                    Ok(())
                }
                Err(why) => Err(why),
            });
            mixed_until = Instant::now();
        }
        let gone = match orders.recv_timeout(if held.is_some() { pace.check } else { pace.unheard }) {
            Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(order @ (Order::Pause | Order::Resume)) => {
                plays = matches!(order, Order::Resume);
                still = 0;
                held.as_ref().is_some_and(|(stream, _)| outputs.play(stream, plays).is_err())
            }
            Ok(Order::Lost(of)) => of == turn,
            Ok(Order::Again) => {
                next_try = Instant::now();
                true
            }
            Err(RecvTimeoutError::Timeout) => held.as_ref().is_some_and(|(_, name)| {
                let now = facts.asked.load(Ordering::Relaxed);
                still = if plays && now == asked { still + 1 } else { 0 };
                asked = now;
                still >= STILL || outputs.chosen().is_some_and(|other| name.as_ref() != Some(&other))
            }),
        };
        if gone && held.take().is_some() {
            facts.open.store(false, Ordering::Release);
            mixed_until = Instant::now();
        }
        if held.is_none() {
            // Not the hours of a sleep.
            let passed = mixed_until.elapsed().min(pace.unheard * 4);
            mixed_until = Instant::now();
            if plays {
                unheard.resize((passed.as_secs_f32() * mixer.sample_rate() as f32) as usize * 2, 0.0);
                mixer.mix(&mut unheard);
            }
        }
    }
    drop(held);
    facts.open.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{AudioBus, Sound};

    const QUICK: Pace = Pace { unheard: Duration::from_millis(2), check: Duration::from_millis(10) };

    #[derive(Default)]
    struct System {
        chosen: Option<&'static str>,
        /// Who was opened, and how to say that it is gone.
        opened: Vec<(&'static str, Lost)>,
        plays: bool,
        /// Whether the stream has stopped asking for samples.
        dead: bool,
        facts: Option<Arc<Facts>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<System>>);

    impl Outputs for Fake {
        type Stream = ();

        fn chosen(&mut self) -> Option<String> {
            let system = self.0.lock().unwrap();
            // Asked at every check, so a living stream has always asked for more since the last one, however slow the
            // computer is.
            if let Some(facts) = system.facts.as_ref().filter(|_| !system.dead) {
                facts.note_asked();
            }
            Some(system.chosen?.into())
        }

        fn open(&mut self, lost: Lost, facts: &Arc<Facts>) -> Result<((), u32, u16), AudioError> {
            let mut system = self.0.lock().unwrap();
            let name = system.chosen.ok_or_else(|| AudioError::Unsupported("nothing to play on".into()))?;
            system.opened.push((name, lost));
            system.facts = Some(facts.clone());
            Ok(((), 44_100, 2))
        }

        fn play(&mut self, (): &(), plays: bool) -> Result<(), AudioError> {
            self.0.lock().unwrap().plays = plays;
            Ok(())
        }
    }

    fn start(chosen: Option<&'static str>) -> (Fake, Arc<AudioMixer>, Keeper, Result<(), AudioError>) {
        let (fake, mixer) = (Fake::default(), Arc::new(AudioMixer::new(48_000)));
        fake.0.lock().unwrap().chosen = chosen;
        let (keeper, first) = Keeper::start(fake.clone(), mixer.clone(), QUICK);
        (fake, mixer, keeper, first)
    }

    #[track_caller]
    fn soon(what: &str, is: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !is() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    impl Fake {
        fn names(&self) -> Vec<&'static str> {
            self.0.lock().unwrap().opened.iter().map(|(name, _)| *name).collect()
        }
    }

    #[test]
    fn an_output_that_goes_away_is_opened_again_when_it_is_back() {
        let (fake, _, mut keeper, first) = start(Some("speakers"));
        first.unwrap();
        assert_eq!((keeper.facts.rate(), keeper.facts.channels()), (Some(44_100), Some(2)));
        fake.0.lock().unwrap().chosen = None;
        fake.0.lock().unwrap().opened[0].1.tell();
        soon("the loss is noticed", || !keeper.facts.is_open());
        fake.0.lock().unwrap().chosen = Some("speakers");
        soon("it is open again", || keeper.facts.is_open());
        // The first stream says it once more, which no longer matters.
        fake.0.lock().unwrap().opened[0].1.tell();
        std::thread::sleep(QUICK.check * 4);
        assert_eq!(fake.names(), ["speakers"; 2]);
        keeper.stop();
        assert!(!keeper.facts.is_open());
    }

    #[test]
    fn sound_moves_to_the_output_the_system_chose() {
        let (fake, _, keeper, first) = start(Some("speakers"));
        first.unwrap();
        fake.0.lock().unwrap().chosen = Some("headphones");
        soon("the headphones are open", || fake.names() == ["speakers", "headphones"] && keeper.facts.is_open());
    }

    #[test]
    fn an_output_that_should_hold_more_is_opened_again() {
        let (outputs, _mixer, keeper, _) = start(Some("speakers"));
        keeper.hold(0);
        keeper.hold(30);
        soon("it is opened once more", || outputs.names().len() == 2 && keeper.facts.is_open());
    }

    #[test]
    fn a_stream_that_stops_without_a_word_is_opened_again_but_a_paused_one_is_left_alone() {
        let (fake, _, keeper, first) = start(Some("speakers"));
        first.unwrap();
        keeper.play(false);
        soon("it is paused", || !fake.0.lock().unwrap().plays);
        fake.0.lock().unwrap().dead = true;
        std::thread::sleep(QUICK.check * 8);
        assert_eq!(fake.names().len(), 1);
        keeper.play(true);
        soon("it is opened again", || fake.names().len() > 1);
    }

    #[test]
    fn sounds_go_on_unheard_while_there_is_no_output_and_a_pause_holds_them() {
        let (fake, mixer, keeper, first) = start(None);
        assert!(first.is_err() && !keeper.facts.is_open());
        let sound = Sound::from_levels(&[0.5; 960], 48_000, "short").unwrap();
        keeper.play(false);
        std::thread::sleep(Duration::from_millis(50));
        let handle = mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        std::thread::sleep(Duration::from_millis(50));
        assert!(mixer.is_playing(handle));
        keeper.play(true);
        soon("the sound ends", || !mixer.is_playing(handle));
        // A pause from before counts for a stream that is opened later.
        keeper.play(false);
        fake.0.lock().unwrap().plays = true;
        fake.0.lock().unwrap().chosen = Some("speakers");
        soon("it is open", || keeper.facts.is_open());
        assert!(!fake.0.lock().unwrap().plays);
    }
}
