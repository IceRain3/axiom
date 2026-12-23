//! Work off the game's thread: a few threads shared by all games of the
//! process. Whoever starts a job asks for its result between two ticks.
use axiom_core::{Error, Result};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

type Work = Box<dyn FnOnce() + Send>;

struct Pool {
    waiting: Mutex<VecDeque<Work>>,
    more: Condvar,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<&'static Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let pool: &'static Pool = Box::leak(Box::new(Pool {
            waiting: Mutex::default(),
            more: Condvar::new(),
        }));
        // One core is left to the game itself.
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        for at in 0..cores.saturating_sub(1).clamp(1, 4) {
            let thread = std::thread::Builder::new().name(format!("axiom-job-{at}"));
            let started = thread.spawn(move || loop {
                let work = {
                    let mut waiting = held(&pool.waiting);
                    loop {
                        if let Some(work) = waiting.pop_front() {
                            break work;
                        }
                        waiting = pool
                            .more
                            .wait(waiting)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                };
                work();
            });
            if let Err(error) = started {
                eprintln!("a background thread did not start: {error}");
            }
        }
        pool
    })
}

struct Slot<T> {
    result: Mutex<Option<Result<T>>>,
    done: Condvar,
}

/// A piece of work that runs or has run. Dropping it forgets the result.
pub struct Job<T>(Arc<Slot<T>>);

impl<T: Send + 'static> Job<T> {
    pub fn start(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let slot = Arc::new(Slot {
            result: Mutex::new(None),
            done: Condvar::new(),
        });
        let place = Arc::downgrade(&slot);
        let run = move || {
            // Nobody waits for it any more.
            if place.strong_count() == 0 {
                return;
            }
            let result = catch_unwind(AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(Error("the background work broke down".into())));
            if let Some(slot) = place.upgrade() {
                *held(&slot.result) = Some(result);
                slot.done.notify_all();
            }
        };
        let pool = pool();
        held(&pool.waiting).push_back(Box::new(run));
        pool.more.notify_one();
        Self(slot)
    }

    /// The result once it is there; later calls give nothing.
    pub fn take(&self) -> Option<Result<T>> {
        held(&self.0.result).take()
    }

    /// Wait for the result, for tests and tools without frames.
    pub fn wait(&self, longest: Duration) -> Option<Result<T>> {
        let result = held(&self.0.result);
        let (mut result, _) = self
            .0
            .done
            .wait_timeout_while(result, longest, |result| result.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        result.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_gives_its_result_once_and_a_panic_is_an_error() {
        let jobs: Vec<_> = (0..50).map(|at| Job::start(move || Ok(at * 2))).collect();
        for (at, job) in jobs.iter().enumerate() {
            let result = job.wait(Duration::from_secs(20)).unwrap().unwrap();
            assert_eq!(result, at * 2);
            assert!(job.take().is_none());
        }
        let broken: Job<()> = Job::start(|| panic!("on purpose"));
        let error = broken.wait(Duration::from_secs(20)).unwrap().unwrap_err();
        assert!(error.0.contains("broke down"));
        let after = Job::start(|| Ok(1));
        assert_eq!(after.wait(Duration::from_secs(20)).unwrap().unwrap(), 1);
    }
}
