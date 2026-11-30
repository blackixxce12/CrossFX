//! The bounded run time of an elevated helper (driver design rev 2 §3.2.1 "Time limits", exit 13;
//! the APO design §4.2).
//!
//! Every helper run has a limit (the driver helper: 180 s for `install`, 120 s for `remove`). Two
//! things keep it:
//!
//! - a [`Deadline`], checked between steps: once it has passed, the helper makes no further change,
//!   says where it stopped and exits 13, and the write-ahead journal lets the next run finish or
//!   undo the step; the single-run lock is waited for only within the time left
//!   ([`Deadline::remaining`]);
//! - a [`Watchdog`] for a step that does not return (a PnP call stuck in the system): when the
//!   limit passes while it is armed, it runs its expiry action — the helper's prints where it stood
//!   and ends the process with 13. It never tries to roll back, which would call into the same
//!   stuck path.
//!
//! Time is read through a [`Clock`], so the rules are tested without waiting.

use std::fmt;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The time has run out at a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedOut {
    /// The step that was not started (or not finished).
    pub at: String,
    /// The run's limit.
    pub limit: Duration,
}

impl fmt::Display for TimedOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the time limit of {} s was reached at {}; the next run finishes or undoes it",
            self.limit.as_secs(),
            self.at
        )
    }
}

impl std::error::Error for TimedOut {}

/// A monotonic clock: the time since some fixed instant.
pub trait Clock {
    /// Now.
    fn now(&self) -> Duration;
}

/// The system's monotonic clock, from its creation.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock(Instant);

impl SystemClock {
    /// A clock starting now.
    #[must_use]
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// A run's deadline.
#[derive(Debug, Clone)]
pub struct Deadline<C> {
    clock: C,
    start: Duration,
    limit: Duration,
}

impl<C: Clock> Deadline<C> {
    /// A deadline `limit` from now on `clock`.
    pub fn new(clock: C, limit: Duration) -> Self {
        let start = clock.now();
        Self {
            clock,
            start,
            limit,
        }
    }

    /// The run's limit.
    pub const fn limit(&self) -> Duration {
        self.limit
    }

    /// The time left; zero once it has passed.
    pub fn remaining(&self) -> Duration {
        let spent = self.clock.now().saturating_sub(self.start);
        self.limit.saturating_sub(spent)
    }

    /// `Ok` while time is left before `step`; [`TimedOut`] once it has passed.
    pub fn check(&self, step: &str) -> Result<(), TimedOut> {
        if self.remaining().is_zero() {
            Err(TimedOut {
                at: step.to_owned(),
                limit: self.limit,
            })
        } else {
            Ok(())
        }
    }
}

impl Deadline<SystemClock> {
    /// A deadline `limit` from now on the system's clock.
    #[must_use]
    pub fn starting_now(limit: Duration) -> Self {
        Self::new(SystemClock::new(), limit)
    }
}

/// A thread that runs an expiry action once `limit` passes, unless disarmed first (dropping it
/// disarms it).
#[derive(Debug)]
pub struct Watchdog {
    disarm: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// Arm it: `on_expiry` runs on the watchdog's thread once `limit` passes, if the watchdog is
    /// still armed then. The helper's action prints where it stood and ends the process with
    /// `TerminateProcess(GetCurrentProcess(), 13)` — never `std::process::exit`, whose
    /// `ExitProcess` runs every DLL's detach under the loader lock and could hang on the very call
    /// the watchdog guards.
    pub fn arm(limit: Duration, on_expiry: impl FnOnce() + Send + 'static) -> Self {
        let (disarm, armed) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("helper watchdog".into())
            .spawn(move || {
                if armed.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    on_expiry();
                }
            })
            .ok();
        Self {
            disarm: Some(disarm),
            thread,
        }
    }

    /// Disarm it and wait for its thread: after this the expiry action has either run already or
    /// never will.
    pub fn disarm(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(disarm) = self.disarm.take() {
            let _ = disarm.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    use super::*;

    /// A clock the test moves.
    #[derive(Clone, Default)]
    struct Manual(Rc<Cell<Duration>>);

    impl Manual {
        fn advance(&self, by: Duration) {
            self.0.set(self.0.get() + by);
        }
    }

    impl Clock for Manual {
        fn now(&self) -> Duration {
            self.0.get()
        }
    }

    const INSTALL: Duration = Duration::from_secs(180);

    #[test]
    fn the_deadline_counts_down_and_stops_the_next_step() {
        let clock = Manual::default();
        clock.advance(Duration::from_secs(1000));
        let deadline = Deadline::new(clock.clone(), INSTALL);
        assert_eq!(deadline.remaining(), INSTALL);
        assert_eq!(deadline.check("E1"), Ok(()));
        clock.advance(Duration::from_secs(179));
        assert_eq!(deadline.remaining(), Duration::from_secs(1));
        assert_eq!(deadline.check("E4"), Ok(()));
        clock.advance(Duration::from_secs(1));
        let timed_out = deadline.check("E5").expect_err("time is up");
        assert_eq!(
            timed_out,
            TimedOut {
                at: "E5".into(),
                limit: INSTALL
            }
        );
        assert_eq!(crate::Refusal::from(timed_out).exit_code(), 13);
        clock.advance(Duration::from_secs(3600));
        assert_eq!(deadline.remaining(), Duration::ZERO);
    }

    #[test]
    fn the_system_clock_deadline_starts_full() {
        let deadline = Deadline::starting_now(INSTALL);
        assert!(deadline.remaining() > Duration::from_secs(179));
        assert_eq!(deadline.limit(), INSTALL);
    }

    #[test]
    fn an_armed_watchdog_runs_its_action_once_the_limit_passes() {
        let (fired, heard) = mpsc::channel();
        let watchdog = Watchdog::arm(Duration::from_millis(20), move || {
            let _ = fired.send(());
        });
        assert!(heard.recv_timeout(Duration::from_secs(10)).is_ok());
        watchdog.disarm();
    }

    #[test]
    fn a_disarmed_watchdog_never_runs_its_action() {
        let fired = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&fired);
        let watchdog = Watchdog::arm(Duration::from_secs(60), move || {
            flag.store(true, Ordering::SeqCst);
        });
        watchdog.disarm();
        assert!(!fired.load(Ordering::SeqCst));

        let fired = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&fired);
        drop(Watchdog::arm(Duration::from_secs(60), move || {
            flag.store(true, Ordering::SeqCst);
        }));
        assert!(!fired.load(Ordering::SeqCst));
    }
}
