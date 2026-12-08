//! The display's refresh, for the visualizer's even pace ([`crossfx_ui::Refresh`]): the desktop
//! compositor's own timing, asked for and changed by nothing.

use crossfx_ui::Refresh;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// The compositor's refresh, on a clock that says `now` (in seconds) at this moment. `None` when
/// Windows does not say, or says nothing to go by; with two displays it speaks of the main one.
#[must_use]
pub fn refresh(now: f64) -> Option<Refresh> {
    let mut timing = DWM_TIMING_INFO {
        cbSize: u32::try_from(size_of::<DWM_TIMING_INFO>()).ok()?,
        ..DWM_TIMING_INFO::default()
    };
    let (mut counter, mut frequency) = (0, 0);
    // SAFETY: three queries, each into a value on the stack. Since Windows 8.1 the compositor's
    // timing belongs to no window and the handle has to be null.
    unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &raw mut timing).ok()?;
        QueryPerformanceCounter(&raw mut counter).ok()?;
        QueryPerformanceFrequency(&raw mut frequency).ok()?;
    }
    on_clock(
        timing.qpcVBlank,
        timing.qpcRefreshPeriod,
        counter,
        frequency,
        now,
    )
}

/// A refresh at `vblank` and every `period`, in ticks of a counter that stands at `counter` and
/// makes `frequency` a second, on the clock that says `now`.
fn on_clock(vblank: u64, period: u64, counter: i64, frequency: i64, now: f64) -> Option<Refresh> {
    let seconds = |ticks: i64| ticks as f64 / frequency as f64;
    let period = seconds(i64::try_from(period).ok()?);
    // Before now or, as Windows may give it, the one to come.
    let since = seconds(counter.checked_sub(i64::try_from(vblank).ok()?)?);
    // From 20 to 500 a second. One of long ago says nothing of where they are now: the compositor
    // has slept since.
    let sound = (0.002..=0.05).contains(&period) && since.abs() < 1.0;
    sound.then_some(Refresh {
        period,
        at: now - since,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREQUENCY: i64 = 10_000_000;

    #[test]
    fn the_counter_s_ticks_come_out_on_the_window_s_clock() {
        let refresh = on_clock(50_000_000, 69_444, 50_020_000, FREQUENCY, 12.5).expect("144 Hz");
        assert!((refresh.period - 1.0 / 144.0).abs() < 1e-6);
        assert!((refresh.at - 12.498).abs() < 1e-9);
        // The one to come.
        let refresh = on_clock(50_030_000, 166_667, 50_020_000, FREQUENCY, 12.5).expect("60 Hz");
        assert!((refresh.at - 12.501).abs() < 1e-9);
    }

    #[test]
    fn a_timing_that_says_nothing_is_none() {
        let now = 50_000_000;
        for (vblank, period) in [
            (now as u64, 0),
            (now as u64, 1_000_000),
            (now as u64, u64::MAX),
            (u64::MAX, 166_667),
            (now as u64 - 20_000_000, 166_667),
            (0, 166_667),
        ] {
            assert_eq!(
                on_clock(vblank, period, now, FREQUENCY, 1.0),
                None,
                "{vblank} {period}"
            );
        }
        assert_eq!(on_clock(1, 166_667, 1, 0, 1.0), None, "no frequency");
    }
}
