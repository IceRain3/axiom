//! Explicit host-owned lifecycle and bounded fixed-step scheduling.
use crate::{Engine, Error, Result, Services};
use serde::Serialize;

pub const FIXED_STEP_SECONDS: f64 = 1.0 / 60.0;
const MAX_FRAME_SECONDS: f64 = 0.1;
const MAX_FIXED_STEPS: u32 = 6;
const EPSILON: f64 = 1e-12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Start,
    Input,
    Fixed,
    Frame,
    Stop,
}

#[derive(Debug, Clone, Copy)]
pub struct PhaseContext {
    /// Fixed phases receive the prospective tick, frame and stop phases
    /// receive the last completed tick.
    pub tick: u64,
    pub frame: u64,
    pub delta_seconds: f64,
    pub alpha: f64,
}

type Handler = Box<dyn FnMut(&mut Services, PhaseContext) -> Result<()> + Send + Sync>;
pub(crate) struct Hook {
    pub(crate) phase: Phase,
    pub(crate) handler: Handler,
}

pub(crate) struct PluginHooks {
    pub(crate) name: &'static str,
    pub(crate) hooks: Vec<Hook>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationState {
    Ready,
    Running,
    Paused,
    Faulted,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FrameReport {
    pub frame: u64,
    pub tick: u64,
    pub fixed_steps: u32,
    pub delta_seconds: f64,
    pub discarded_seconds: f64,
    pub alpha: f64,
    pub paused: bool,
}

/// Owns a sealed engine. The host supplies elapsed time and explicitly
/// calls shutdown, including after a hook failure. No worker threads,
/// wall-clock reads or automatic rollback.
pub struct Application {
    engine: Engine,
    state: ApplicationState,
    attempted: usize,
    frame: u64,
    tick: u64,
    accumulator: f64,
    real_time: bool,
}

/// Whether a frame has time for one more tick after `ticks` of them took
/// `spent` seconds. Two are fine when one is quicker than what it simulates:
/// a slow picture is made up for. More only when all of them together take no
/// longer than one should: else the frame would be so long that the next one
/// has as many to catch up with, for ever.
fn worth_another(ticks: u32, spent: f64) -> bool {
    match ticks {
        1 => spent <= FIXED_STEP_SECONDS,
        _ => spent + spent / f64::from(ticks) <= FIXED_STEP_SECONDS,
    }
}

impl Application {
    pub fn new(mut engine: Engine) -> Self {
        engine.sealed = true;
        Self {
            engine,
            state: ApplicationState::Ready,
            attempted: 0,
            frame: 0,
            tick: 0,
            accumulator: 0.0,
            real_time: false,
        }
    }

    /// For hosts that show the simulation while it runs: ticks that take
    /// long are not caught up with: a frame has at most two of them when they
    /// take most of the time they simulate, and one when they take more. Without
    /// it a slow frame would make the next one run more ticks and be slower
    /// still; with it a heavy scene runs slower instead. Off by default, so
    /// that checks and tests do not depend on the speed of the computer.
    pub fn set_real_time(&mut self, real_time: bool) {
        self.real_time = real_time;
    }

    pub fn state(&self) -> ApplicationState {
        self.state
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Trusted access between lifecycle calls. Composition is sealed.
    /// Do not manually advance a service also driven by lifecycle callbacks.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    fn context(&self) -> PhaseContext {
        PhaseContext {
            tick: self.tick,
            frame: self.frame,
            delta_seconds: 0.0,
            alpha: 0.0,
        }
    }

    fn call(&mut self, index: usize, phase: Phase, context: PhaseContext) -> Result<()> {
        let plugin = &mut self.engine.lifecycle[index];
        if let Some(hook) = plugin.hooks.iter_mut().find(|hook| hook.phase == phase) {
            (hook.handler)(&mut self.engine.services, context)
                .map_err(|error| Error(format!("{} {phase:?}: {error}", plugin.name)))?;
        }
        Ok(())
    }

    fn run_phase(&mut self, phase: Phase, context: PhaseContext) -> Result<()> {
        for index in 0..self.attempted {
            if let Err(error) = self.call(index, phase, context) {
                self.state = ApplicationState::Faulted;
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn start(&mut self) -> Result<()> {
        if self.state != ApplicationState::Ready {
            return Err(Error("application can start only once".into()));
        }
        let context = self.context();
        for index in 0..self.engine.lifecycle.len() {
            // Include the failing plugin in subsequent cleanup; it may
            // have acquired resources before returning an error.
            self.attempted = index + 1;
            if let Err(error) = self.call(index, Phase::Start, context) {
                self.state = ApplicationState::Faulted;
                return Err(error);
            }
        }
        self.state = ApplicationState::Running;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<()> {
        if self.state != ApplicationState::Running {
            return Err(Error("application is not running".into()));
        }
        self.accumulator = 0.0;
        self.state = ApplicationState::Paused;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<()> {
        if self.state != ApplicationState::Paused {
            return Err(Error("application is not paused".into()));
        }
        self.state = ApplicationState::Running;
        Ok(())
    }

    /// Advance one host frame. Input and Fixed run in that order for each
    /// simulation tick; Frame runs once even while paused. Long frame gaps
    /// are clamped, avoiding an unbounded catch-up loop.
    pub fn advance(&mut self, elapsed_seconds: f64) -> Result<FrameReport> {
        if !matches!(
            self.state,
            ApplicationState::Running | ApplicationState::Paused
        ) {
            return Err(Error("application is not active".into()));
        }
        if !elapsed_seconds.is_finite() || elapsed_seconds < 0.0 {
            return Err(Error("invalid frame delta".into()));
        }
        let frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| Error("frame counter exhausted".into()))?;
        let delta_seconds = elapsed_seconds.min(MAX_FRAME_SECONDS);
        let paused = self.state == ApplicationState::Paused;
        let mut discarded_seconds = if paused {
            elapsed_seconds
        } else {
            elapsed_seconds - delta_seconds
        };
        let mut fixed_steps = 0;
        let started = std::time::Instant::now();
        if !paused {
            self.accumulator += delta_seconds;
            while self.accumulator + EPSILON >= FIXED_STEP_SECONDS && fixed_steps < MAX_FIXED_STEPS
            {
                let Some(tick) = self.tick.checked_add(1) else {
                    self.state = ApplicationState::Faulted;
                    return Err(Error("simulation tick exhausted".into()));
                };
                let context = PhaseContext {
                    tick,
                    frame,
                    delta_seconds: FIXED_STEP_SECONDS,
                    alpha: 0.0,
                };
                self.run_phase(Phase::Input, context)?;
                self.run_phase(Phase::Fixed, context)?;
                self.tick = tick;
                self.accumulator = (self.accumulator - FIXED_STEP_SECONDS).max(0.0);
                fixed_steps += 1;
                if self.real_time && !worth_another(fixed_steps, started.elapsed().as_secs_f64()) {
                    break;
                }
            }
            // Only a fractional remainder survives. This also handles the
            // rounding boundary if the step budget has been exhausted.
            if self.accumulator >= FIXED_STEP_SECONDS {
                let remainder = self.accumulator % FIXED_STEP_SECONDS;
                discarded_seconds += self.accumulator - remainder;
                self.accumulator = remainder;
            }
        }
        let alpha = self.accumulator / FIXED_STEP_SECONDS;
        self.run_phase(
            Phase::Frame,
            PhaseContext {
                tick: self.tick,
                frame,
                delta_seconds,
                alpha,
            },
        )?;
        self.frame = frame;
        Ok(FrameReport {
            frame,
            tick: self.tick,
            fixed_steps,
            delta_seconds,
            discarded_seconds,
            alpha,
            paused,
        })
    }

    /// Call Stop in reverse registration order for every attempted start,
    /// even if a callback fails. Return the first error; shutdown is
    /// idempotent and a stopped application cannot be restarted.
    pub fn shutdown(&mut self) -> Result<()> {
        let context = self.context();
        let mut first = None;
        for index in (0..self.attempted).rev() {
            if let Err(error) = self.call(index, Phase::Stop, context) {
                first.get_or_insert(error);
            }
        }
        self.attempted = 0;
        self.accumulator = 0.0;
        self.state = ApplicationState::Stopped;
        first.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plugin, PluginContext};

    #[derive(Default)]
    struct Trace(Vec<(&'static str, Phase, u64)>);

    struct Recorder {
        name: &'static str,
        fail: Option<Phase>,
    }

    impl Plugin for Recorder {
        fn name(&self) -> &'static str {
            self.name
        }
        fn dependencies(&self) -> &'static [&'static str] {
            if self.name == "second" {
                &["first"]
            } else {
                &[]
            }
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            if self.name == "first" {
                context.service(Trace::default())?;
            }
            for phase in [
                Phase::Start,
                Phase::Input,
                Phase::Fixed,
                Phase::Frame,
                Phase::Stop,
            ] {
                let name = self.name;
                let fail = self.fail;
                context.on_phase(phase, move |services, ctx| {
                    services
                        .get_mut::<Trace>()
                        .unwrap()
                        .0
                        .push((name, phase, ctx.tick));
                    if fail == Some(phase) {
                        return Err(Error("intentional".into()));
                    }
                    Ok(())
                })?;
            }
            Ok(())
        }
    }

    fn fixture(first: Option<Phase>, second: Option<Phase>) -> Application {
        let mut engine = Engine::new();
        engine
            .add(Recorder {
                name: "first",
                fail: first,
            })
            .unwrap()
            .add(Recorder {
                name: "second",
                fail: second,
            })
            .unwrap();
        Application::new(engine)
    }

    fn trace(app: &Application) -> &[(&'static str, Phase, u64)] {
        &app.engine().services().get::<Trace>().unwrap().0
    }

    #[test]
    fn phases_order_and_reverse_shutdown() {
        let mut app = fixture(None, None);
        app.start().unwrap();
        let report = app.advance(FIXED_STEP_SECONDS).unwrap();
        assert_eq!(report.tick, 1);
        assert_eq!(report.frame, 1);
        app.shutdown().unwrap();
        use Phase::*;
        assert_eq!(
            trace(&app),
            &[
                ("first", Start, 0),
                ("second", Start, 0),
                ("first", Input, 1),
                ("second", Input, 1),
                ("first", Fixed, 1),
                ("second", Fixed, 1),
                ("first", Frame, 1),
                ("second", Frame, 1),
                ("second", Stop, 1),
                ("first", Stop, 1),
            ]
        );
        app.shutdown().unwrap();
        assert_eq!(trace(&app).len(), 10);
    }

    #[test]
    fn fixed_clock_bounds_catchup_and_preserves_fraction() {
        let mut app = fixture(None, None);
        app.start().unwrap();
        let half = FIXED_STEP_SECONDS * 0.5;
        let report = app.advance(half).unwrap();
        assert_eq!(report.fixed_steps, 0);
        assert!((report.alpha - 0.5).abs() < 1e-9);
        assert_eq!(app.advance(half).unwrap().fixed_steps, 1);
        let report = app.advance(1.0).unwrap();
        assert_eq!(report.fixed_steps, 6);
        assert_eq!(report.tick, 7);
        assert!((report.discarded_seconds - 0.9).abs() < 1e-9);
        assert!(report.alpha < 1e-9);
    }

    #[test]
    fn slow_ticks_are_not_caught_up_with_in_real_time() {
        struct Slow;
        impl Plugin for Slow {
            fn name(&self) -> &'static str {
                "slow"
            }
            fn build(&self, context: &mut PluginContext) -> Result<()> {
                context.on_phase(Phase::Fixed, |_, _| {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    Ok(())
                })
            }
        }
        let mut engine = Engine::new();
        engine.add(Slow).unwrap();
        let mut app = Application::new(engine);
        app.start().unwrap();
        assert_eq!(app.advance(0.1).unwrap().fixed_steps, 6);
        app.set_real_time(true);
        let report = app.advance(0.1).unwrap();
        assert_eq!(report.fixed_steps, 1);
        assert!(report.discarded_seconds > 0.08 - 1e-6, "{report:?}");
        // The debt is gone: the next frame does not begin with it.
        assert_eq!(app.advance(0.0).unwrap().fixed_steps, 0);
    }

    #[test]
    fn a_frame_catches_up_only_with_quick_ticks() {
        let ticks = |each: f64| {
            let mut ticks = 1;
            while ticks < MAX_FIXED_STEPS && worth_another(ticks, each * f64::from(ticks)) {
                ticks += 1;
            }
            ticks
        };
        let counts = [0.001, 0.0027, 0.004, 0.0084, 0.010, 0.0158, 0.017, 0.1].map(ticks);
        assert_eq!(counts, [6, 6, 4, 2, 2, 2, 1, 1]);
    }

    #[test]
    fn pause_keeps_frame_updates_without_simulation_debt() {
        let mut app = fixture(None, None);
        app.start().unwrap();
        app.advance(FIXED_STEP_SECONDS * 0.5).unwrap();
        app.pause().unwrap();
        let report = app.advance(10.0).unwrap();
        assert!(report.paused);
        assert_eq!(report.tick, 0);
        assert_eq!(report.alpha, 0.0);
        assert_eq!(report.discarded_seconds, 10.0);
        assert_eq!(trace(&app).last(), Some(&("second", Phase::Frame, 0)));
        app.resume().unwrap();
        assert_eq!(
            app.advance(FIXED_STEP_SECONDS * 0.5).unwrap().fixed_steps,
            0
        );
        assert_eq!(
            app.advance(FIXED_STEP_SECONDS * 0.5).unwrap().fixed_steps,
            1
        );
    }

    #[test]
    fn failed_start_cleans_attempted_plugins_only() {
        let mut app = fixture(Some(Phase::Start), None);
        assert!(app.start().is_err());
        assert_eq!(app.state(), ApplicationState::Faulted);
        assert!(app.advance(0.0).is_err());
        app.shutdown().unwrap();
        assert_eq!(
            trace(&app),
            &[("first", Phase::Start, 0), ("first", Phase::Stop, 0)]
        );
    }

    #[test]
    fn failed_step_faults_and_shutdown_continues_after_error() {
        let mut app = fixture(Some(Phase::Fixed), Some(Phase::Stop));
        app.start().unwrap();
        assert!(app.advance(FIXED_STEP_SECONDS).is_err());
        assert_eq!(app.tick(), 0);
        assert_eq!(app.frame(), 0);
        assert_eq!(app.state(), ApplicationState::Faulted);
        assert!(app.shutdown().is_err());
        assert_eq!(app.state(), ApplicationState::Stopped);
        assert_eq!(trace(&app).last(), Some(&("first", Phase::Stop, 0)));
        assert!(app.shutdown().is_ok());
    }

    #[test]
    fn invalid_transitions_and_delta_do_not_change_state() {
        let mut app = fixture(None, None);
        assert!(app.advance(0.0).is_err());
        assert!(app.pause().is_err());
        assert!(app
            .engine_mut()
            .add(Recorder {
                name: "third",
                fail: None
            })
            .is_err());
        app.start().unwrap();
        assert!(app.start().is_err());
        for delta in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(app.advance(delta).is_err());
        }
        assert_eq!(app.state(), ApplicationState::Running);
        assert_eq!(app.tick(), 0);
        assert_eq!(app.frame(), 0);
        app.shutdown().unwrap();
        assert!(app.start().is_err());
    }
}
