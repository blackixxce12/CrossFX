//! When the visualizer takes its next step, and with it the window its next frame.
//!
//! The strip steps thirty times a second, as the original's does. Up to 1.1.2 the window painted
//! sixty frames a second while sound played and every second one was a step: a frame was counted
//! as a sixtieth of a second whatever it had taken (egui's `stable_dt` after a timed wait), and
//! one that found the engine's meters unchanged was followed by a wait of a thirtieth instead of a
//! sixtieth. Such a step came a frame and a half late, 50 to 60 ms after the one before, twice a
//! second (`docs/1.1.1-comparison.md`).
//!
//! Here the steps have a clock of their own, [`Cadence`]. They lie on an even grid, whatever other
//! frames the window paints in between and however late one of them wakes, and the window is asked
//! for a frame when the next one is due and for none in between. Where the display's
//! refresh is known ([`Refresh`], on Windows) the grid is a whole number of refreshes, each step a
//! quarter into its own: a picture on the edge between two refreshes would show in either, which
//! is a step a whole refresh early or late.

/// The time between two steps, in seconds (`FxVisualizer.cpp:58`: `1.0 / 30.0`).
const STEP: f64 = 1.0 / 30.0;

/// How early a frame painted for something else may take the step, where the refresh is not known.
const EARLY: f64 = 0.001;

/// How far into a refresh its step is due, as a share of it: past the edge, with the rest of the
/// refresh left for a timer that wakes late and for the painting.
const INTO_REFRESH: f64 = 0.25;

/// The display's refresh, in seconds on the clock egui gives a frame's time in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Refresh {
    /// From one to the next.
    pub period: f64,
    /// When one of them was.
    pub at: f64,
}

impl Refresh {
    /// The time between two steps: the whole number of refreshes nearest to a thirtieth of a
    /// second, and the larger of two as near, as the original has it at 75 Hz.
    fn step(self) -> f64 {
        (STEP / self.period).round().max(1.0) * self.period
    }

    /// The moment nearest to `time` that is a quarter into a refresh.
    fn snap(self, time: f64) -> f64 {
        let first = self.at + INTO_REFRESH * self.period;
        first + ((time - first) / self.period).round() * self.period
    }
}

/// The strip's steps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Cadence {
    /// When the next one is due; `None` while the strip is at rest.
    due: Option<f64>,
}

impl Cadence {
    pub(super) const fn new() -> Self {
        Self { due: None }
    }

    /// When the next step is due.
    pub(super) const fn due(self) -> Option<f64> {
        self.due
    }

    /// The strip has come to rest: the next sound steps at once.
    pub(super) const fn rest(&mut self) {
        self.due = None;
    }

    /// How many steps a frame at `now` takes. More than one only when a whole step was missed.
    pub(super) fn steps(&mut self, now: f64, refresh: Option<Refresh>) -> usize {
        let step = refresh.map_or(STEP, Refresh::step);
        let snap = |time: f64| refresh.map_or(time, |refresh| refresh.snap(time));
        // With the refresh known a frame may be as early as the refresh the step is due in.
        let early = refresh.map_or(EARLY, |refresh| INTO_REFRESH * refresh.period);
        // At rest, or a new window's clock, which starts at nothing again.
        let Some(due) = self.due.filter(|due| due - now < 2.0 * step) else {
            self.due = Some(snap(now + step));
            return 1;
        };
        let late = now + early - due;
        if late < 0.0 {
            return 0;
        }
        let steps = 1.0 + (late / step).floor();
        let mut next = snap(due + steps * step);
        if next <= now + early {
            // The refresh is another than it was: the window is on another display.
            next = snap(now + step);
        }
        self.due = Some(next);
        // Finite and at least one; a cast that saturates is cut to the history's depth anyway.
        steps as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A display and a timer to try the cadence on, with the clock in hand.
    struct Bench {
        hz: f64,
        /// When one of its refreshes was.
        at: f64,
        /// How late each timed wake is, in turn.
        late: Vec<f64>,
        /// From the wake to the picture handed over.
        paint: f64,
        /// Whether the cadence is told of the refresh.
        told: bool,
        /// The rate it is told, when that is another display's: the main one's, where Windows'
        /// compositor speaks of no other.
        told_hz: Option<f64>,
        /// Frames painted for something else, a pointer moving over the window, this far apart.
        others: Option<f64>,
    }

    impl Bench {
        fn new(hz: f64) -> Self {
            Self {
                hz,
                at: 0.0037,
                late: vec![0.0003, 0.0009, 0.0001, 0.0006, 0.0015],
                paint: 0.0015,
                told: true,
                told_hz: None,
                others: None,
            }
        }

        /// The refreshes between one new picture on the display and the next, and the number of
        /// frames painted, over `steps` pictures. The first comes when the sound does, anywhere in
        /// a refresh; from the second on they are in step with the display.
        fn run(&self, steps: usize) -> (Vec<i64>, usize) {
            let period = 1.0 / self.hz;
            let refresh = Refresh {
                period: self.told_hz.map_or(period, |hz| 1.0 / hz),
                at: self.at,
            };
            let mut cadence = Cadence::new();
            let (mut now, mut other) = (0.01, self.others.unwrap_or(f64::INFINITY));
            let mut wake = now;
            let mut shown = Vec::new();
            let mut frames = 0;
            let mut late = self.late.iter().cycle();
            while shown.len() < steps {
                frames += 1;
                if cadence.steps(now, self.told.then_some(refresh)) > 0 {
                    // It is seen from the first refresh after it was handed over.
                    let refreshes = (now + self.paint - self.at) / period;
                    shown.push(refreshes.ceil() as i64);
                    wake = cadence.due().expect("a strip that moves").max(now)
                        + late.next().expect("a cycle");
                }
                now = wake.min(other);
                if other <= now {
                    other += self.others.unwrap_or(f64::INFINITY);
                }
            }
            let between = shown.windows(2).map(|pair| pair[1] - pair[0]).collect();
            (between, frames)
        }
    }

    #[test]
    fn every_step_lasts_the_same_number_of_refreshes() {
        for (hz, refreshes) in [
            (50.0, 2),
            (59.94, 2),
            (60.0, 2),
            (75.0, 3),
            (100.0, 3),
            (120.0, 4),
            (144.0, 5),
            (240.0, 8),
        ] {
            // Wherever the refresh falls against the clock.
            for part in 0..8 {
                let bench = Bench {
                    at: f64::from(part) / 8.0 / hz,
                    ..Bench::new(hz)
                };
                let (between, frames) = bench.run(600);
                assert!(
                    between[1..].iter().all(|&n| n == refreshes),
                    "{hz} Hz, {part}: {:?}",
                    &between[..20]
                );
                assert_eq!(frames, 600, "{hz} Hz: no frame without a step");
            }
        }
    }

    #[test]
    fn a_late_wake_does_not_push_the_steps_after_it() {
        for (hz, refreshes) in [(60.0, 2_i64), (75.0, 3), (144.0, 5)] {
            let mut late = vec![0.0004; 50];
            late[20] = 1.0 / hz + 0.0004;
            let bench = Bench {
                late,
                ..Bench::new(hz)
            };
            let (between, _) = bench.run(50);
            let odd: Vec<i64> = between
                .iter()
                .copied()
                .filter(|&n| n != refreshes)
                .collect();
            // One picture a refresh late, and the next one in its place again.
            assert_eq!(odd, [refreshes + 1, refreshes - 1], "{hz} Hz");
        }
    }

    #[test]
    fn windows_coarse_timer_keeps_the_rate() {
        // Before version 1803 Windows has no better timer than its tick, 15.6 ms.
        for hz in [60.0, 75.0, 144.0] {
            let bench = Bench {
                late: vec![0.002, 0.014, 0.009, 0.0155, 0.005, 0.0],
                ..Bench::new(hz)
            };
            let (between, _) = bench.run(301);
            let step = (hz / 30.0).round();
            let expected = 300.0 * step;
            let sum = between.iter().sum::<i64>() as f64;
            assert!((sum - expected).abs() <= 3.0, "{hz} Hz: {sum}");
        }
    }

    #[test]
    fn frames_painted_for_something_else_do_not_move_the_steps() {
        for (hz, refreshes) in [(60.0, 2), (75.0, 3), (144.0, 5)] {
            for apart in [0.002, 0.007, 0.011] {
                let bench = Bench {
                    others: Some(apart),
                    ..Bench::new(hz)
                };
                let (between, _) = bench.run(400);
                assert!(
                    between[1..].iter().all(|&n| n == refreshes),
                    "{hz} Hz, {apart}: {:?}",
                    &between[..20]
                );
            }
        }
    }

    #[test]
    fn with_no_refresh_known_the_steps_keep_thirty_a_second() {
        for hz in [60.0, 75.0, 144.0] {
            let bench = Bench {
                told: false,
                ..Bench::new(hz)
            };
            let (between, frames) = bench.run(301);
            assert_eq!(frames, 301);
            let seconds = between.iter().sum::<i64>() as f64 / hz;
            assert!((seconds - 10.0).abs() < 0.03, "{hz} Hz: {seconds}");
            let ideal = hz / 30.0;
            for n in between {
                assert!((n as f64 - ideal).abs() <= 1.0, "{hz} Hz: {n}");
            }
        }
    }

    /// pb2: told the refresh of a display other than the window's, the steps come out no better
    /// than told none, and on a slower display worse: a step a refresh late, 50 ms at 60 Hz. So a
    /// refresh that is not the window's monitor's is not passed on.
    #[test]
    fn a_refresh_other_than_the_window_s_display_s_is_no_better_than_none() {
        for (hz, told, worse) in [
            (60.0, 144.0, true),
            (60.0, 75.0, true),
            (75.0, 60.0, false),
            (144.0, 60.0, false),
        ] {
            // The longest and the shortest time between two pictures, in refreshes.
            let gaps = |bench: Bench| -> (i64, i64) {
                let (between, _) = bench.run(600);
                let between = &between[1..];
                (
                    *between.iter().max().expect("steps"),
                    *between.iter().min().expect("steps"),
                )
            };
            let wrong = gaps(Bench {
                told_hz: Some(told),
                ..Bench::new(hz)
            });
            let none = gaps(Bench {
                told: false,
                ..Bench::new(hz)
            });
            let right = gaps(Bench::new(hz));
            let spread = |(longest, shortest): (i64, i64)| longest - shortest;
            assert!(
                none.0 <= wrong.0 && spread(none) <= spread(wrong),
                "{hz} Hz told {told}: {none:?} against {wrong:?}"
            );
            assert_eq!(
                none.0 < wrong.0,
                worse,
                "{hz} Hz told {told}: {none:?} against {wrong:?}"
            );
            assert_eq!(spread(right), 0, "{hz} Hz: {right:?}");
        }
    }

    #[test]
    fn a_stall_is_caught_up_in_one_frame() {
        let mut cadence = Cadence::new();
        assert_eq!(cadence.steps(1.0, None), 1);
        assert_eq!(cadence.steps(1.01, None), 0);
        assert_eq!(cadence.steps(1.11, None), 3);
        assert_eq!(cadence.steps(1.115, None), 0);
        let due = cadence.due().expect("moving");
        assert!((due - (1.0 + 4.0 * STEP)).abs() < 1e-9, "{due}");
    }

    #[test]
    fn a_new_window_s_clock_and_a_rest_start_the_steps_anew() {
        let mut cadence = Cadence::new();
        assert_eq!(cadence.steps(500.0, None), 1);
        assert_eq!(cadence.steps(0.2, None), 1, "another window");
        assert!((cadence.due().expect("moving") - 0.2 - STEP).abs() < 1e-9);
        cadence.rest();
        assert_eq!(cadence.due(), None);
        assert_eq!(cadence.steps(90.0, None), 1, "no hundred steps to catch up");
    }

    #[test]
    fn the_window_on_another_display_goes_on_at_that_one_s_pace() {
        let refresh = |hz: f64| {
            Some(Refresh {
                period: 1.0 / hz,
                at: 0.001,
            })
        };
        let mut cadence = Cadence::new();
        let mut now = 1.0;
        for hz in [60.0, 60.0, 144.0, 144.0, 60.0, 75.0, 75.0] {
            assert_eq!(cadence.steps(now, refresh(hz)), 1, "{hz} Hz");
            let next = cadence.due().expect("moving");
            assert!((0.015..0.06).contains(&(next - now)), "{hz} Hz: {next}");
            now = next;
        }
    }
}
