use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};

use horizon_core::threading::WorkScheduler;

/// Runs `count` independent jobs and returns when all of them have ended. They may run in any order and
/// on any thread, so a caller joins results by index.
///
/// The job is shared by `Arc`, because the workers of a [`WorkScheduler`] can't borrow from the caller's
/// stack without unsafe code. Put what a job reads and writes behind an `Arc` as well.
pub trait Jobs: Sync {
    fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>);

    /// The cooker calls it now and then to say how much of its work is done, from 0 to 1.
    fn reached(&self, _share: f32) {}

    /// Says before the next [`run`](Self::run) that its jobs take the cooker up to this share, so that each of them can count.
    fn reaches(&self, _share: f32) {}
}

/// Things that jobs use one after the other, so that not every job has to make its own. There are never more of them than
/// jobs at work, and all of them go when this does.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Kept<T>(Mutex<Vec<T>>);

#[cfg(not(target_arch = "wasm32"))]
impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Default> Kept<T> {
    pub fn with<R>(&self, job: impl FnOnce(&mut T) -> R) -> R {
        let list = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        let kept = list().pop();
        let mut kept = kept.unwrap_or_default();
        let result = job(&mut kept);
        list().push(kept);
        result
    }
}

/// One job after the other on the caller's thread, for the web and for tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct SerialJobs;

impl Jobs for SerialJobs {
    fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
        (0..count).for_each(|index| job(index));
    }
}

struct Batch {
    count: usize,
    next: AtomicUsize,
    /// Jobs that have not ended, and whether one of them panicked.
    left: Mutex<(usize, bool)>,
    ended: Condvar,
    /// `None` once all have ended. Helpers that never got a worker can wait for long after that, and what the jobs worked
    /// on is as large as the mesh.
    job: RwLock<Option<Arc<dyn Fn(usize) + Send + Sync>>>,
}

/// Counts a job as ended even when it panics, or the caller would wait for ever.
struct Ending<'a>(&'a Batch, bool);
impl Drop for Ending<'_> {
    fn drop(&mut self) {
        let mut left = self.0.left.lock().unwrap_or_else(|e| e.into_inner());
        left.0 -= 1;
        left.1 |= !self.1;
        if left.0 == 0 {
            self.0.ended.notify_all();
        }
    }
}

impl Batch {
    fn work(&self) {
        loop {
            let index = self.next.fetch_add(1, Ordering::Relaxed);
            if index >= self.count {
                return;
            }
            // It counts as ended when the job is given back as well.
            let mut ending = Ending(self, false);
            let job = self.job.read().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(job) = job {
                job(index);
            }
            ending.1 = true;
        }
    }
}

/// The caller takes jobs too. So a batch also ends when it is started from one of the scheduler's own
/// workers and every other worker is busy, and on the web, where work only runs from the pump.
impl Jobs for Arc<WorkScheduler> {
    fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
        static BATCHES: AtomicUsize = AtomicUsize::new(0);
        if count == 0 {
            return;
        }
        let batch = Arc::new(Batch {
            count,
            next: AtomicUsize::new(0),
            left: Mutex::new((count, false)),
            ended: Condvar::new(),
            job: RwLock::new(Some(job)),
        });
        let id = BATCHES.fetch_add(1, Ordering::Relaxed);
        for helper in 1..self.most_at_once().min(count) {
            let batch = batch.clone();
            let work = move |_| {
                batch.work();
                Ok(())
            };
            self.start(format!("nanite-jobs-{id}-{helper}"), "Cooking", work, None, false);
        }
        batch.work();
        let mut left = batch.left.lock().unwrap_or_else(|e| e.into_inner());
        while left.0 > 0 {
            left = batch.ended.wait(left).unwrap_or_else(|e| e.into_inner());
        }
        *batch.job.write().unwrap_or_else(PoisonError::into_inner) = None;
        assert!(!left.1, "a cook job panicked");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn squares(jobs: &dyn Jobs, count: usize) -> Vec<usize> {
        let results = Arc::new(Mutex::new(vec![0; count]));
        let into = results.clone();
        jobs.run(count, Arc::new(move |i| into.lock().unwrap()[i] = i * i + 1));
        let results = results.lock().unwrap();
        results.clone()
    }

    #[test]
    fn every_job_runs_once_with_any_number_of_workers() {
        let expected = squares(&SerialJobs, 200);
        for workers in [1, 2, 8] {
            assert_eq!(squares(&WorkScheduler::new(workers), 200), expected);
        }
    }

    /// Also while a helper still waits for a worker.
    #[test]
    fn a_batch_that_has_ended_holds_nothing() {
        let scheduler = WorkScheduler::new(2);
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let gate = Arc::new(Mutex::new(gate));
        for busy in 0..2 {
            let gate = gate.clone();
            let block = move |_| {
                _ = gate.lock().unwrap().recv();
                Ok(())
            };
            scheduler.start(format!("busy {busy}"), "busy", block, None, false);
        }
        let held = Arc::new(());
        let own = held.clone();
        scheduler.run(16, Arc::new(move |_| _ = &own));
        assert_eq!(Arc::strong_count(&held), 1);
        drop(open);
    }

    #[test]
    fn a_batch_started_from_the_only_worker_ends() {
        let scheduler = WorkScheduler::new(1);
        let inner = scheduler.clone();
        let (done, ended) = std::sync::mpsc::channel();
        let work = move |_| {
            done.send(squares(&inner, 16).len()).unwrap();
            Ok(())
        };
        scheduler.start("outer", "outer", work, None, false);
        assert_eq!(ended.recv_timeout(std::time::Duration::from_secs(10)), Ok(16));
    }
}
