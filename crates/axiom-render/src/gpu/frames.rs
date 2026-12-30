//! Waiting for the screen on a thread of its own. A graphics API hands out
//! the next picture of a window when the screen has taken one, and while a
//! computer is locked or its monitor sleeps that may take a second or never
//! come. The host asks for a picture, goes on with its game and is woken
//! when the picture is there; it reads input only then, so that what is
//! drawn is as new as can be.
use axiom_core::{Error, Result};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What pictures come from: the surface of a window, or a test.
pub(crate) trait Display: Send + 'static {
    type Settings: Clone + PartialEq + Send + 'static;
    type Picture: Send + 'static;
    /// Wait for the next picture; none when there is none this time.
    fn next(&mut self, settings: &Self::Settings) -> Result<Option<Self::Picture>>;
    fn show(&mut self, picture: Self::Picture);
    /// Give a picture back that nothing was drawn into. A screen that
    /// counts what it handed out has to get every one again: Direct3D 12
    /// waits for each until a time runs out.
    fn let_go(&mut self, picture: Self::Picture);
}

/// Tells the host that a picture has come.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How long the last picture was waited for and how long showing one took.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ScreenTimes {
    pub acquire: Duration,
    pub present: Duration,
}

enum Order<D: Display> {
    Next(D::Settings, Instant),
    Show(D::Picture),
    LetGo(D::Picture),
}

struct Arrived<D: Display> {
    settings: D::Settings,
    picture: Result<Option<D::Picture>>,
}

/// The thread and the picture it has brought. One picture is out at a time:
/// asked for, held by the host, or given back to be shown.
pub(crate) struct Frames<D: Display> {
    // Dropped first: what comes later is let go of by the thread.
    held: Option<D::Picture>,
    arrivals: Option<Receiver<Arrived<D>>>,
    orders: Option<Sender<Order<D>>>,
    asked: Option<Instant>,
    times: Arc<Mutex<ScreenTimes>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn hold(times: &Mutex<ScreenTimes>) -> std::sync::MutexGuard<'_, ScreenTimes> {
    times.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<D: Display> Frames<D> {
    pub fn start(mut display: D, wake: Wake) -> Result<Self> {
        let (orders, waiting) = std::sync::mpsc::channel::<Order<D>>();
        let (arrive, arrivals) = std::sync::mpsc::channel();
        let times = Arc::new(Mutex::new(ScreenTimes::default()));
        let measured = times.clone();
        let thread = std::thread::Builder::new()
            .name("axiom-screen".into())
            .spawn(move || {
                for order in waiting {
                    match order {
                        Order::Next(settings, from) => {
                            std::thread::sleep(from.saturating_duration_since(Instant::now()));
                            let start = Instant::now();
                            let picture = display.next(&settings);
                            hold(&measured).acquire = start.elapsed();
                            let arrived = arrive.send(Arrived { settings, picture });
                            // Nobody may be there any more.
                            if let Err(std::sync::mpsc::SendError(lost)) = arrived {
                                if let Ok(Some(picture)) = lost.picture {
                                    display.let_go(picture);
                                }
                            }
                            wake();
                        }
                        Order::Show(picture) => {
                            let start = Instant::now();
                            display.show(picture);
                            hold(&measured).present = start.elapsed();
                        }
                        Order::LetGo(picture) => display.let_go(picture),
                    }
                }
            })
            .map_err(|error| Error(format!("no thread for the screen: {error}")))?;
        Ok(Self {
            held: None,
            arrivals: Some(arrivals),
            orders: Some(orders),
            asked: None,
            times,
            thread: Some(thread),
        })
    }

    fn order(&self, order: Order<D>) -> Result<()> {
        let orders = self.orders.as_ref();
        orders
            .and_then(|orders| orders.send(order).ok())
            .ok_or_else(|| Error("the thread of the screen is gone".into()))
    }

    /// Ask for a picture, not before a moment, unless one is asked for or
    /// here already.
    pub fn ask(&mut self, settings: &D::Settings, from: Instant) -> Result<()> {
        // Closed ones are being replaced: nothing comes from them.
        if self.orders.is_some() && self.asked.is_none() && self.held.is_none() {
            self.order(Order::Next(settings.clone(), from))?;
            self.asked = Some(from);
        }
        Ok(())
    }

    /// Whether a picture for these settings is here. One for others, from
    /// before the window changed, is let go and asked for again.
    pub fn ready(&mut self, settings: &D::Settings) -> Result<bool> {
        if self.held.is_some() {
            return Ok(true);
        }
        let Some(arrivals) = &self.arrivals else {
            return Ok(false);
        };
        let arrived = match arrivals.try_recv() {
            Ok(arrived) => arrived,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => {
                self.asked = None;
                return Err(Error("the thread of the screen is gone".into()));
            }
        };
        self.asked = None;
        let fits = arrived.settings == *settings;
        match arrived.picture? {
            Some(picture) if fits => {
                self.held = Some(picture);
                Ok(true)
            }
            Some(picture) => {
                self.order(Order::LetGo(picture))?;
                self.ask(settings, Instant::now())?;
                Ok(false)
            }
            None => {
                self.ask(settings, Instant::now() + Duration::from_millis(10))?;
                Ok(false)
            }
        }
    }

    pub fn take(&mut self) -> Option<D::Picture> {
        self.held.take()
    }

    /// Give the picture back that is here, undrawn.
    pub fn let_go(&mut self) {
        if let Some(picture) = self.held.take() {
            // Without the thread there is no screen either.
            let _ = self.order(Order::LetGo(picture));
        }
    }

    /// Give a taken picture back, undrawn.
    pub fn give_back(&mut self, picture: D::Picture) {
        let _ = self.order(Order::LetGo(picture));
    }

    pub fn show(&mut self, picture: D::Picture) -> Result<()> {
        self.order(Order::Show(picture))
    }

    /// How long a picture has been waited for; none when none is due.
    pub fn waits(&self, now: Instant) -> Option<Duration> {
        self.asked
            .map(|asked| now.saturating_duration_since(asked))
            .filter(|waits| !waits.is_zero())
    }

    pub fn times(&self) -> ScreenTimes {
        *hold(&self.times)
    }

    /// Let the thread end. True once it has and the window is free for
    /// another.
    pub fn close(&mut self) -> bool {
        self.let_go();
        let late = self.arrivals.take().and_then(|late| late.try_recv().ok());
        if let Some(Ok(Some(picture))) = late.map(|late| late.picture) {
            self.give_back(picture);
        }
        self.orders = None;
        self.asked = None;
        if self
            .thread
            .as_ref()
            .is_some_and(|thread| thread.is_finished())
        {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
        self.thread.is_none()
    }
}

impl<D: Display> Drop for Frames<D> {
    fn drop(&mut self) {
        // A screen that never answers does not keep the game from ending.
        let end = Instant::now() + Duration::from_secs(2);
        while !self.close() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A screen that takes as long as it is told.
    struct Slow {
        wait: Arc<Mutex<Duration>>,
        shown: Arc<AtomicUsize>,
    }

    impl Display for Slow {
        type Settings = u32;
        type Picture = u32;
        fn next(&mut self, settings: &u32) -> Result<Option<u32>> {
            let wait = *self.wait.lock().unwrap();
            std::thread::sleep(wait);
            match settings {
                0 => Err(Error("lost".into())),
                size => Ok(Some(*size)),
            }
        }
        fn show(&mut self, _: u32) {
            self.shown.fetch_add(1, Ordering::Relaxed);
        }
        fn let_go(&mut self, _: u32) {}
    }

    /// A screen that hands out one picture and the next when that one is
    /// back, as Direct3D 12 does: until then a wait takes its longest.
    struct Counting {
        there: Arc<AtomicUsize>,
        gaps: Arc<AtomicUsize>,
    }

    impl Display for Counting {
        type Settings = u32;
        type Picture = u32;
        fn next(&mut self, settings: &u32) -> Result<Option<u32>> {
            if self.there.swap(0, Ordering::SeqCst) == 0 {
                self.gaps.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Some(*settings))
        }
        fn show(&mut self, _: u32) {
            self.there.store(1, Ordering::SeqCst);
        }
        fn let_go(&mut self, picture: u32) {
            self.show(picture);
        }
    }

    #[test]
    fn every_picture_goes_back_to_the_screen() {
        let (there, gaps) = (Arc::new(AtomicUsize::new(1)), Arc::new(AtomicUsize::new(0)));
        let display = Counting {
            there: there.clone(),
            gaps: gaps.clone(),
        };
        let (woken, waking) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(move || {
            let _ = woken.send(());
        });
        let mut frames = Frames::start(display, wake).unwrap();
        let wait = || waking.recv_timeout(Duration::from_secs(5)).unwrap();
        for size in 1..20 {
            // Asked for before the window changed.
            frames.ask(&(size - 1), Instant::now()).unwrap();
            wait();
            assert!(!frames.ready(&size).unwrap());
            wait();
            assert!(frames.ready(&size).unwrap());
            match size % 3 {
                0 => frames.let_go(),
                1 => {
                    let picture = frames.take().unwrap();
                    frames.give_back(picture);
                }
                _ => {
                    let picture = frames.take().unwrap();
                    frames.show(picture).unwrap();
                }
            }
        }
        // One that nobody has looked at, and then the end.
        frames.ask(&1, Instant::now()).unwrap();
        wait();
        while !frames.close() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(gaps.load(Ordering::SeqCst), 0, "waits without a picture");
        assert_eq!(there.load(Ordering::SeqCst), 1);
    }

    fn slow(
        wait: u64,
    ) -> (
        Frames<Slow>,
        Arc<Mutex<Duration>>,
        Arc<AtomicUsize>,
        Receiver<()>,
    ) {
        let wait = Arc::new(Mutex::new(Duration::from_millis(wait)));
        let shown = Arc::new(AtomicUsize::new(0));
        let display = Slow {
            wait: wait.clone(),
            shown: shown.clone(),
        };
        let (woken, waking) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(move || {
            let _ = woken.send(());
        });
        (Frames::start(display, wake).unwrap(), wait, shown, waking)
    }

    #[test]
    fn a_slow_screen_holds_up_nobody() {
        let (mut frames, wait, shown, waking) = slow(150);
        let start = Instant::now();
        frames.ask(&7, start).unwrap();
        frames.ask(&7, start).unwrap();
        assert!(!frames.ready(&7).unwrap());
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "it returns at once"
        );
        std::thread::sleep(Duration::from_millis(20));
        assert!(frames.waits(Instant::now()).unwrap() >= Duration::from_millis(20));
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(frames.ready(&7).unwrap() && frames.ready(&7).unwrap());
        assert_eq!(frames.waits(Instant::now()), None);
        assert!(frames.times().acquire >= Duration::from_millis(150));
        let picture = frames.take().unwrap();
        frames.show(picture).unwrap();
        // Another size: the picture of the old one is not drawn into.
        *wait.lock().unwrap() = Duration::ZERO;
        frames.ask(&7, Instant::now()).unwrap();
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!frames.ready(&8).unwrap());
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(frames.ready(&8).unwrap());
        assert_eq!(frames.take(), Some(8));
        assert_eq!(shown.load(Ordering::Relaxed), 1);
        assert!(waking.try_recv().is_err(), "asked for once each time");
    }

    #[test]
    fn a_picture_comes_no_sooner_than_wanted_and_errors_are_told_once() {
        let (mut frames, _, _, waking) = slow(0);
        let from = Instant::now() + Duration::from_millis(60);
        frames.ask(&1, from).unwrap();
        // Not by the clock: the machine may have been busy meanwhile.
        let before = from - Duration::from_millis(1);
        assert_eq!(frames.waits(before), None, "it is not due");
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(Instant::now() >= from);
        assert!(frames.ready(&1).unwrap());
        frames.take();
        frames.ask(&0, Instant::now()).unwrap();
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(frames.ready(&0), Err(Error("lost".into())));
        assert_eq!(frames.ready(&0), Ok(false));
    }

    #[test]
    fn closing_waits_for_the_thread_only_when_asked_to() {
        let (mut frames, ..) = slow(100);
        frames.ask(&1, Instant::now()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(!frames.close(), "it is still waiting for the screen");
        // The host goes on meanwhile and may ask as ever.
        assert_eq!(frames.ask(&1, Instant::now()), Ok(()));
        assert_eq!(frames.ready(&1), Ok(false));
        while !frames.close() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
