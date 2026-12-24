//! What a window does about a screen that shows frames too fast, too slowly
//! or not at all.
use std::io::Write;
use std::time::{Duration, Instant};

/// The refresh rate a system tells, as it is: 59 is short for 59.94.
pub(super) fn true_rate(millihertz: u32) -> Option<f64> {
    let told = f64::from(millihertz) / 1000.0;
    let whole = [24.0, 30.0, 60.0, 120.0, 144.0, 240.0];
    let short = whole.iter().find(|rate| told == **rate - 1.0);
    let rate = short.map_or(told, |rate| rate * 1000.0 / 1001.0);
    (10.0..=1000.0).contains(&rate).then_some(rate)
}

/// Whether vertical sync does what its name says. Some computers show every
/// frame at once in spite of it; frames are then kept at the rate of the
/// monitor by the clock.
#[derive(Debug, Default)]
pub(super) struct SyncGuard {
    monitor: Option<f64>,
    counted: Option<(Instant, u32)>,
    limiting: bool,
}

impl SyncGuard {
    /// The monitor the window is on now. Another one is measured anew.
    pub fn set_monitor(&mut self, rate: Option<f64>) {
        if self.monitor != rate {
            *self = Self {
                monitor: rate,
                ..Self::default()
            };
        }
    }

    /// The window or the choice of the player changed.
    pub fn restart(&mut self) {
        self.set_monitor(None);
    }

    /// A frame was shown with vertical sync on. True when it turns out not
    /// to work.
    pub fn shown(&mut self, now: Instant) -> bool {
        let Some(rate) = self.monitor.filter(|_| !self.limiting) else {
            return false;
        };
        let (start, frames) = self.counted.get_or_insert((now, 0));
        *frames += 1;
        let seconds = now.duration_since(*start).as_secs_f64();
        // The first frames fill the queue and may come fast.
        if seconds < 0.25 {
            return false;
        }
        let shown = f64::from(*frames - 1) / seconds;
        self.counted = None;
        self.limiting = shown > rate * 1.2 + 5.0;
        self.limiting
    }

    /// Frames a second to keep to.
    pub fn limit(&self) -> Option<f64> {
        self.monitor.filter(|_| self.limiting)
    }
}

/// What to do about a screen that takes no frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Remedy {
    /// Begin again with the window.
    Reopen,
    /// Go on through another graphics API.
    OtherApi,
}

#[derive(Debug, Default)]
pub(super) struct StallWatch {
    /// Since when, and how many long waits have ended since.
    since: Option<(Instant, u32)>,
    tried: Option<(Remedy, Instant)>,
    good: Option<Instant>,
    told: bool,
}

/// No game waits so long for a frame when all is well.
pub(super) const LONG_WAIT: Duration = Duration::from_millis(300);

impl StallWatch {
    /// A frame came after such a wait.
    pub fn came(&mut self, now: Instant, wait: Duration) {
        if wait >= LONG_WAIT {
            let (_, waits) = self.since.get_or_insert((now - wait, 0));
            *waits += 1;
            self.good = None;
            return;
        }
        // One frame in time does not mean that all is well again.
        let good = *self.good.get_or_insert(now);
        if now.duration_since(good) >= Duration::from_secs(1) {
            let other = matches!(self.tried, Some((Remedy::OtherApi, _)));
            *self = Self {
                good: Some(good),
                // The API that failed is not gone back to.
                tried: self.tried.filter(|_| other),
                ..Self::default()
            };
        }
    }

    /// `waits`: how long a frame has been waited for. `seen`: somebody is
    /// likely to look at the window; a locked computer or a window behind
    /// others may take no frames and nothing is wrong. `input`: when the
    /// player last did something.
    pub fn look(
        &mut self,
        now: Instant,
        waits: Option<Duration>,
        seen: bool,
        input: Option<Instant>,
    ) -> Option<Remedy> {
        let waiting = waits.filter(|waits| *waits >= LONG_WAIT);
        if let Some(waits) = waiting {
            self.since.get_or_insert((now - waits, 0));
            self.good = None;
        }
        let (since, waits) = self.since?;
        if !seen {
            // It counts from when it is looked at again.
            self.since = None;
            return None;
        }
        let stalled = waits >= 3 || waiting.is_some_and(|waits| waits >= Duration::from_secs(3));
        if !stalled {
            return None;
        }
        let remedy = match self.tried {
            None => Remedy::Reopen,
            Some((Remedy::Reopen, at)) => {
                // Moving the mouse wakes a monitor, which takes a while.
                let awake = input.is_some_and(|input| {
                    input > since && now.duration_since(input) >= Duration::from_secs(3)
                });
                let long = now.duration_since(at) >= Duration::from_secs(20);
                if !awake && !long {
                    return None;
                }
                Remedy::OtherApi
            }
            Some((Remedy::OtherApi, _)) => return None,
        };
        self.tried = Some((remedy, now));
        self.since = None;
        Some(remedy)
    }

    /// Whether to tell that the screen takes no frames, once each time.
    pub fn tell(&mut self, waits: Option<Duration>) -> bool {
        let long = waits.is_some_and(|waits| waits >= Duration::from_secs(1));
        long && !std::mem::replace(&mut self.told, true)
    }
}

/// What the parts of a frame took, for `AXIOM_FRAME_LOG=<file>`.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct FrameTimes {
    pub ticks: u64,
    pub tick: Duration,
    pub acquire: Duration,
    pub submit: Duration,
    pub present: Duration,
    /// False: the game went on without a frame.
    pub drawn: bool,
}

pub(super) struct FrameLog {
    file: std::io::BufWriter<std::fs::File>,
    start: Instant,
    written: Instant,
}

impl FrameLog {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("AXIOM_FRAME_LOG")?;
        match Self::create(std::path::Path::new(&path)) {
            Ok(log) => Some(log),
            Err(error) => {
                eprintln!("AXIOM_FRAME_LOG: {error}");
                None
            }
        }
    }

    pub fn create(path: &std::path::Path) -> std::io::Result<Self> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(
            file,
            "ms,drawn,ticks,tick_ms,acquire_ms,submit_ms,present_ms"
        )?;
        let now = Instant::now();
        Ok(Self {
            file,
            start: now,
            written: now,
        })
    }

    pub fn write(&mut self, times: &FrameTimes) {
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        let now = Instant::now();
        let _ = writeln!(
            self.file,
            "{:.2},{},{},{:.2},{:.2},{:.2},{:.2}",
            ms(now - self.start),
            u8::from(times.drawn),
            times.ticks,
            ms(times.tick),
            ms(times.acquire),
            ms(times.submit),
            ms(times.present),
        );
        // It is there also when the game is ended from outside.
        if now.duration_since(self.written) >= Duration::from_millis(500) {
            let _ = self.file.flush();
            self.written = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn frames_that_do_not_wait_are_kept_at_the_rate_of_the_monitor() {
        assert_eq!(true_rate(74_000), Some(74.0));
        assert!((true_rate(59_000).unwrap() - 59.94).abs() < 0.01);
        assert_eq!(true_rate(0), None);
        let mut now = Instant::now();
        let mut play = |guard: &mut SyncGuard, step: Duration| {
            (1..1000).any(|_| {
                now += step;
                guard.shown(now)
            })
        };
        // Sixty a second is what the monitor does; a little more is noise.
        let mut guard = SyncGuard::default();
        guard.set_monitor(true_rate(60_000));
        assert!(!play(&mut guard, Duration::from_micros(16_600)));
        assert!(!play(&mut guard, Duration::from_micros(16_000)));
        assert_eq!(guard.limit(), None);
        guard.restart();
        guard.set_monitor(true_rate(60_000));
        assert!(play(&mut guard, MS));
        assert_eq!(guard.limit(), Some(60.0));
        assert!(!play(&mut guard, MS), "it is found once");
        // Another monitor is another matter.
        guard.set_monitor(true_rate(60_000));
        assert_eq!(guard.limit(), Some(60.0));
        guard.set_monitor(true_rate(144_000));
        assert_eq!(guard.limit(), None);
        assert!(play(&mut guard, MS));
        assert_eq!(guard.limit(), Some(144.0));
        // Nobody knows the monitor: nothing is limited.
        guard.restart();
        assert!(!play(&mut guard, MS));
    }

    #[test]
    fn a_screen_without_frames_is_opened_again_and_then_left() {
        let start = Instant::now();
        let mut watch = StallWatch::default();
        let mut now = start;
        let mut wait = |watch: &mut StallWatch, seen, input: Option<Instant>| {
            now += 1000 * MS;
            watch.came(now, 1000 * MS);
            (now, watch.look(now, None, seen, input))
        };
        // Nobody looks: a locked computer.
        for _ in 0..10 {
            assert_eq!(wait(&mut watch, false, None).1, None);
        }
        assert_eq!(wait(&mut watch, true, None).1, None);
        assert_eq!(wait(&mut watch, true, None).1, None);
        assert_eq!(wait(&mut watch, true, None).1, Some(Remedy::Reopen));
        // Still nothing. The player moves the mouse, and the monitor has
        // some seconds to wake.
        let moved = wait(&mut watch, true, None).0 + MS;
        assert_eq!(wait(&mut watch, true, Some(moved)).1, None);
        assert_eq!(wait(&mut watch, true, Some(moved)).1, None);
        assert_eq!(wait(&mut watch, true, Some(moved)).1, None);
        assert_eq!(
            wait(&mut watch, true, Some(moved)).1,
            Some(Remedy::OtherApi)
        );
        for _ in 0..40 {
            assert_eq!(wait(&mut watch, true, Some(moved)).1, None, "once");
        }
    }

    #[test]
    fn frames_in_time_make_a_stall_forgotten() {
        let mut now = Instant::now();
        let mut watch = StallWatch::default();
        assert!(!watch.tell(Some(500 * MS)));
        assert!(watch.tell(Some(1200 * MS)) && !watch.tell(Some(1300 * MS)));
        // One wait without an end counts as well.
        assert_eq!(watch.look(now, Some(2900 * MS), true, None), None);
        let found = watch.look(now, Some(3000 * MS), true, None);
        assert_eq!(found, Some(Remedy::Reopen));
        for _ in 0..120 {
            now += 16 * MS;
            watch.came(now, 2 * MS);
            assert_eq!(watch.look(now, None, true, None), None);
        }
        assert!(watch.tell(Some(1200 * MS)), "the next one is told again");
        let found = watch.look(now, Some(3000 * MS), true, None);
        assert_eq!(found, Some(Remedy::Reopen), "and begins from the start");
    }

    #[test]
    fn the_log_names_what_took_time() {
        let path = std::env::temp_dir().join(format!("axiom-frames-{}.csv", std::process::id()));
        let mut log = FrameLog::create(&path).unwrap();
        log.write(&FrameTimes {
            ticks: 2,
            acquire: 1000 * MS,
            drawn: true,
            ..Default::default()
        });
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.starts_with("ms,drawn,ticks,tick_ms,acquire_ms"));
        assert!(text
            .lines()
            .nth(1)
            .unwrap()
            .ends_with(",1,2,0.00,1000.00,0.00,0.00"));
    }
}
