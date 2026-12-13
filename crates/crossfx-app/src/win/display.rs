//! The display's refresh, for the visualizer's even pace ([`crossfx_ui::Refresh`]): the desktop
//! compositor's own timing, asked for and changed by nothing.
//!
//! Since Windows 8.1 that timing is the main display's. A window on another display whose rate
//! differs is paced better by none at all than by the main one's (`crossfx_ui`'s cadence has the
//! bench): its picture would come a refresh late every few steps, 50 ms at 60 Hz beside a 144 Hz
//! main display. So the rate the window's own monitor runs at, as its display settings say, has to
//! agree. Two displays at one rate whose refreshes fall apart are not told from one.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossfx_ui::Refresh;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::PCWSTR;

/// How long a monitor's rate is taken as read: a change in the display settings shows within it.
const RATE_KEPT: Duration = Duration::from_secs(2);

thread_local! {
    /// The monitor last asked about, its rate, and when that was read.
    static RATE: Cell<Option<(isize, Option<u32>, Instant)>> = const { Cell::new(None) };
}

/// The compositor's refresh, on a clock that says `now` (in seconds) at this moment, for a window
/// whose middle is at `window` (desktop pixels). `None` when Windows does not say, says nothing
/// to go by, or speaks of a display with another rate than the window's.
#[must_use]
pub fn refresh(now: f64, window: Option<(i32, i32)>) -> Option<Refresh> {
    let refresh = compositor(now)?;
    for_window(refresh, window.and_then(monitor_rate))
}

/// `refresh` where `monitor_hz`, the rate of the window's monitor in whole hertz as its display
/// settings give it, agrees with it: within a hertz and a hundredth, for 59.94 Hz read as 59 or 60.
/// A rate not known, or 0 or 1 (the hardware's default), is no reason to doubt it.
fn for_window(refresh: Refresh, monitor_hz: Option<u32>) -> Option<Refresh> {
    let Some(hz) = monitor_hz.filter(|&hz| hz > 1) else {
        return Some(refresh);
    };
    let measured = 1.0 / refresh.period;
    ((f64::from(hz) - measured).abs() <= 1.0 + 0.01 * measured).then_some(refresh)
}

/// The rate of the monitor at `(x, y)`, read again only for another monitor or after
/// [`RATE_KEPT`].
fn monitor_rate((x, y): (i32, i32)) -> Option<u32> {
    // SAFETY: a query by value; the nearest monitor is always one.
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let key = monitor.0 as isize;
    let now = Instant::now();
    if let Some((was, hz, read)) = RATE.get()
        && was == key
        && now.duration_since(read) < RATE_KEPT
    {
        return hz;
    }
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFOEXW>()).ok()?,
            ..MONITORINFO::default()
        },
        ..MONITORINFOEXW::default()
    };
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        ..DEVMODEW::default()
    };
    // SAFETY: two queries into values on the stack, each told its size; the device's name is the
    // first one's, ended by its zero.
    let hz = unsafe {
        GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool()
            && EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &raw mut mode,
            )
            .as_bool()
    }
    .then_some(mode.dmDisplayFrequency);
    RATE.set(Some((key, hz, now)));
    hz
}

/// The compositor's refresh, as [`refresh`] has it before the window's monitor is asked.
fn compositor(now: f64) -> Option<Refresh> {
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
    fn a_window_on_a_display_of_another_rate_is_told_none() {
        // pb2: the compositor speaks of the main display.
        let at = |hz: f64| Refresh {
            period: 1.0 / hz,
            at: 1.0,
        };
        for (main, window, agrees) in [
            (144.0, Some(60), false),
            (60.0, Some(144), false),
            (60.0, Some(75), false),
            (120.0, Some(144), false),
            (165.0, Some(160), false),
            (60.0, Some(60), true),
            (59.94, Some(59), true),
            (59.94, Some(60), true),
            (119.88, Some(119), true),
            (143.98, Some(144), true),
            (60.0, Some(0), true),
            (60.0, Some(1), true),
            (60.0, None, true),
        ] {
            assert_eq!(
                for_window(at(main), window),
                agrees.then_some(at(main)),
                "{main} against {window:?}"
            );
        }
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
