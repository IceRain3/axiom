//! Work off the game's thread: a few threads shared by all games of the
//! process. Whoever starts a job asks for its result between two ticks.
//! The work of games (background calls of modules, as long as they like)
//! and that of the engine (colliders, materials) have threads of their own:
//! neither waits for the other.
use axiom_core::{Error, Result};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Whose work it is.
#[derive(Clone, Copy)]
enum Lane {
    Engine,
    Game,
}

fn pool(lane: Lane) -> &'static Pool {
    static ENGINE: OnceLock<&'static Pool> = OnceLock::new();
    static GAME: OnceLock<&'static Pool> = OnceLock::new();
    let (pool, name) = match lane {
        Lane::Engine => (&ENGINE, "engine"),
        Lane::Game => (&GAME, "game"),
    };
    pool.get_or_init(|| {
        let pool: &'static Pool = Box::leak(Box::new(Pool {
            waiting: Mutex::default(),
            more: Condvar::new(),
        }));
        // One core is left to the game itself.
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        for at in 0..cores.saturating_sub(1).clamp(1, 4) {
            let thread = std::thread::Builder::new().name(format!("axiom-{name}-{at}"));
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
    begun: AtomicBool,
    result: Mutex<Option<Result<T>>>,
    done: Condvar,
}

/// A piece of work that runs or has run. Dropping it forgets the result.
pub struct Job<T>(Arc<Slot<T>>);

impl<T: Send + 'static> Job<T> {
    /// Work of the engine, short.
    pub fn start(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        Self::on(Lane::Engine, work)
    }

    /// Work a game asked for, of any length.
    pub fn start_for_game(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        Self::on(Lane::Game, work)
    }

    fn on(lane: Lane, work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let slot = Arc::new(Slot {
            begun: AtomicBool::new(false),
            result: Mutex::new(None),
            done: Condvar::new(),
        });
        let place = Arc::downgrade(&slot);
        let run = move || {
            // Nobody waits for it any more.
            let Some(slot) = place.upgrade() else {
                return;
            };
            slot.begun.store(true, Ordering::Release);
            drop(slot);
            let result = catch_unwind(AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(Error("the background work broke down".into())));
            if let Some(slot) = place.upgrade() {
                *held(&slot.result) = Some(result);
                slot.done.notify_all();
            }
        };
        let pool = pool(lane);
        held(&pool.waiting).push_back(Box::new(run));
        pool.more.notify_one();
        Self(slot)
    }

    /// The result once it is there; later calls give nothing.
    pub fn take(&self) -> Option<Result<T>> {
        held(&self.0.result).take()
    }

    /// Whether it is being worked on or done, not in a queue.
    pub fn has_begun(&self) -> bool {
        self.0.begun.load(Ordering::Acquire)
    }

    /// Whether the result is there.
    pub fn is_done(&self) -> bool {
        held(&self.0.result).is_some()
    }

    /// Wait until the result is there, for tools that count ticks faster
    /// than the clock.
    pub fn settle(&self) {
        let mut result = held(&self.0.result);
        while result.is_none() {
            result = self
                .0
                .done
                .wait(result)
                .unwrap_or_else(PoisonError::into_inner);
        }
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
        // Work of games takes all its threads; the engine's goes on.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let long: Vec<_> = (0..64)
            .map(|_| {
                let stop = stop.clone();
                Job::start_for_game(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Ok(())
                })
            })
            .collect();
        let after = Job::start(|| Ok(1));
        assert_eq!(after.wait(Duration::from_secs(20)).unwrap().unwrap(), 1);
        assert!(long.iter().all(|job| job.take().is_none()));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
