//! Non-RT parameter watcher for `crossfx_apo.dll` (design rev 4, R4-D38).
//!
//! Windows 11 did not deliver `IAudioProcessingObjectNotifications::HandleNotification` for the
//! non-elevated CAPX `User` writes on the owner's PC (E1b P5: 66 writes, no notification). The
//! owner allowed one background thread inside `audiodg` to watch for new settings, conditional on
//! the updated design and the new live check E1b P5′/P12′. While the object is locked for
//! processing that thread:
//!
//! 1. waits on `RegNotifyChangeKeyValue(REG_NOTIFY_CHANGE_LAST_SET)` for the endpoint's CrossFX
//!    `User` context key (the same key `OpenUserPropertyStore` lives under) and asks the owner to
//!    re-read the store through the documented CAPX API;
//! 2. polls every [`POLL_MS`] when the key cannot be opened or armed, retrying the open;
//! 3. at the [`TICK_MS`] tick (1 s) asks the owner to re-read and rewrite the heartbeat;
//! 4. at [`METER_MS`] (~30 Hz) while audio flows, asks the owner to export the post-DSP meters.
//!
//! The thread never touches the real-time path. It is stopped and joined (up to a bounded wait)
//! when the lock ends or the object drops, and `DllCanUnloadNow` refuses while any watcher thread
//! is alive (the thread also keeps the shared non-RT state alive through an `Arc`).

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_NOTIFY, KEY_QUERY_VALUE, KEY_WOW64_64KEY,
    REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_core::PCWSTR;

/// Poll interval when the `User` key cannot be watched.
pub(crate) const POLL_MS: u32 = 250;
/// Fast post-DSP meter publish interval while audio flows (~30 Hz).
pub(crate) const METER_MS: u32 = 33;
/// Light RAM-only atomic frame-counter check interval while locked + engaged + silent.
pub(crate) const IDLE_WATCH_MS: u32 = 100;
/// Heartbeat, lease and safety re-read interval (1 s).
pub(crate) const TICK_MS: u32 = 1_000;
/// Bounded wait for a stopping watcher thread before it is detached.
const JOIN_WAIT_MS: u32 = 2_000;
/// The most watcher threads at once in one `audiodg`, detached ones that are still inside a hung
/// system call included. Every locked object that processes has one: an output's, and up to two
/// of a microphone, whose RAW streams have an object of their own. An object that gets none stops
/// processing when its frame budget runs out, so the cap is far above what a computer plays and
/// records through; it only bounds what hung calls can pile up.
const MAX_WATCHERS: u32 = 16;

const MMDEVICES_AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio";

/// Why the owner is being woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wake {
    /// Re-read the `User` store and publish if it holds a valid blob.
    pub(crate) refresh: bool,
    /// Rewrite the `Volatile` heartbeat even if nothing changed.
    pub(crate) heartbeat: bool,
    /// Export the latest post-DSP meters snapshot to the `Volatile` store.
    pub(crate) meters: bool,
}

/// How soon the watcher needs its next timeout when not woken by a registry notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeMode {
    /// Sleep until `RegNotifyChangeKeyValue` or `TICK_MS` (zero registry/CPU traffic).
    Idle,
    /// Locked and engaged, currently silent: inspect the RT frame counter every [`IDLE_WATCH_MS`].
    WatchFrames,
    /// Audio actively flowing: export post-DSP meters every [`METER_MS`] (~30 Hz).
    FastMeters,
}

fn endpoint_flow_and_guid(endpoint_id: &str) -> Option<(&'static str, &str)> {
    let (flow, guid) = endpoint_id.split_once("}.")?;
    let flow = match flow {
        "{0.0.0.00000000" => "Render",
        "{0.0.1.00000000" => "Capture",
        _ => return None,
    };
    let valid_guid = guid.len() == 38
        && guid.starts_with('{')
        && guid.ends_with('}')
        && guid[1..37]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-');
    valid_guid.then_some((flow, guid))
}

/// Registry path (under `HKLM`) of the CrossFX `User` context key for an MMDevice endpoint id such
/// as `{0.0.0.00000000}.{aa67bc11-ccb8-46ee-9085-2dc42bda8005}`. `None` for anything else.
pub(crate) fn user_key_path(endpoint_id: &str, context_guid: &str) -> Option<String> {
    let (flow, guid) = endpoint_flow_and_guid(endpoint_id)?;
    Some(format!(
        r"{MMDEVICES_AUDIO}\{flow}\{guid}\FxProperties\{context_guid}\User"
    ))
}

/// A running watcher thread. Dropping it signals stop and waits a bounded time for the thread.
pub(crate) struct Watcher {
    stop: HANDLE,
    finished: HANDLE,
    thread: Option<JoinHandle<()>>,
}

// SAFETY: the handles are event handles owned by this struct, only signalled/watched/closed here.
unsafe impl Send for Watcher {}

impl Watcher {
    /// Start the watcher. `on_wake` runs on the watcher thread (COM MTA initialised).
    pub(crate) fn spawn<F>(user_key: Option<String>, mut on_wake: F) -> Option<Self>
    where
        F: FnMut(Wake) -> WakeMode + Send + 'static,
    {
        if crate::THREADS_ALIVE.load(core::sync::atomic::Ordering::Acquire) >= MAX_WATCHERS {
            return None;
        }
        // SAFETY: plain manual-reset unnamed events owned by this struct.
        let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        let finished = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(event) => event,
            Err(_) => {
                // SAFETY: `stop` was created just above and is not shared yet.
                unsafe {
                    let _ = CloseHandle(stop);
                }
                return None;
            }
        };
        let stop_raw = stop.0 as usize;
        let finished_raw = finished.0 as usize;
        crate::THREADS_ALIVE.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        let spawned = std::thread::Builder::new()
            .name("crossfx-apo-params".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || {
                let stop = HANDLE(stop_raw as *mut core::ffi::c_void);
                let finished = HANDLE(finished_raw as *mut core::ffi::c_void);
                struct Alive;
                impl Drop for Alive {
                    fn drop(&mut self) {
                        crate::THREADS_ALIVE.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
                    }
                }
                let _alive = Alive;
                // SAFETY: initialise COM (MTA) for the CAPX calls the owner makes from this thread.
                let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
                run(stop, user_key, &mut on_wake);
                // Drop the callback (and its `Arc` to the shared state) while COM is still
                // initialised, so a detached watcher's last reference is released on an MTA thread.
                drop(on_wake);
                // SAFETY: the watcher's own finished event; the owner may wait on it.
                unsafe {
                    let _ = SetEvent(finished);
                }
            });
        match spawned {
            Ok(thread) => Some(Self {
                stop,
                finished,
                thread: Some(thread),
            }),
            Err(_) => {
                crate::THREADS_ALIVE.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
                // SAFETY: both events were created above and are not shared with any thread.
                unsafe {
                    let _ = CloseHandle(stop);
                    let _ = CloseHandle(finished);
                }
                None
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: `stop` is a live event handle owned by `self`.
        unsafe {
            let _ = SetEvent(self.stop);
        }
        // Wait a bounded time for the thread to finish its current callback. If it is stuck in a
        // system call it keeps its own `Arc` alive and exits later; the handles stay open in that
        // rare case (a tiny leak) rather than being closed under a live waiter.
        // SAFETY: `finished` is a live event handle owned by `self`.
        let waited = unsafe { WaitForSingleObject(self.finished, JOIN_WAIT_MS) };
        if waited == WAIT_OBJECT_0 {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            // SAFETY: the thread has exited; nothing else uses the handles.
            unsafe {
                let _ = CloseHandle(self.stop);
                let _ = CloseHandle(self.finished);
            }
        } else {
            // Detach: the thread releases its `Arc` when it exits.
            let _ = self.thread.take();
        }
    }
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct KeyGuard(HKEY);
impl Drop for KeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: key opened by `RegOpenKeyExW` on this thread.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

struct EventGuard(HANDLE);
impl Drop for EventGuard {
    fn drop(&mut self) {
        // SAFETY: event created on this thread.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_user_key(path: &str) -> Option<KeyGuard> {
    let wide: Vec<u16> = path.encode_utf16().chain(core::iter::once(0)).collect();
    let mut hkey = HKEY::default();
    // SAFETY: `wide` is NUL-terminated and outlives the call; `hkey` receives the handle.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wide.as_ptr()),
            Some(0),
            KEY_NOTIFY | KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &raw mut hkey,
        )
    };
    (rc == ERROR_SUCCESS).then_some(KeyGuard(hkey))
}

fn arm_notify(k: &KeyGuard, ev: &EventGuard) -> bool {
    // SAFETY: valid key and event handles owned by this thread, async notification.
    let rc = unsafe {
        RegNotifyChangeKeyValue(k.0, false, REG_NOTIFY_CHANGE_LAST_SET, Some(ev.0), true)
    };
    rc == ERROR_SUCCESS
}

fn run<F: FnMut(Wake) -> WakeMode>(stop: HANDLE, user_key: Option<String>, on_wake: &mut F) {
    let mut key = user_key.as_deref().and_then(open_user_key);
    // SAFETY: unnamed auto-reset event for registry change notifications.
    let change = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
        .ok()
        .map(EventGuard);

    let tick_interval = Duration::from_millis(u64::from(TICK_MS));
    let meter_interval = Duration::from_millis(u64::from(METER_MS));
    let idle_watch_interval = Duration::from_millis(u64::from(IDLE_WATCH_MS));
    let mut armed = false;
    let mut last_tick = Instant::now();
    let mut last_refresh = Instant::now();
    let mut last_meter = Instant::now();
    let poll_interval = Duration::from_millis(u64::from(POLL_MS));
    let mut mode = on_wake(Wake {
        refresh: false,
        heartbeat: false,
        meters: false,
    });
    loop {
        if !armed {
            // Reopen each time arming failed: a context key may appear after lock, or have been
            // deleted and recreated by a repair.
            key = user_key.as_deref().and_then(open_user_key);
            armed = match (key.as_ref(), change.as_ref()) {
                (Some(k), Some(ev)) => arm_notify(k, ev),
                _ => false,
            };
        }
        let tick_rem = tick_interval.saturating_sub(last_tick.elapsed());
        let mode_rem = match mode {
            WakeMode::FastMeters => meter_interval.saturating_sub(last_meter.elapsed()),
            WakeMode::WatchFrames => idle_watch_interval.saturating_sub(last_meter.elapsed()),
            WakeMode::Idle => tick_rem,
        };
        let timeout = if armed {
            tick_rem
                .min(mode_rem)
                .as_millis()
                .clamp(1, u128::from(TICK_MS)) as u32
        } else {
            let poll_cap = match mode {
                WakeMode::FastMeters => METER_MS,
                WakeMode::WatchFrames => IDLE_WATCH_MS.min(POLL_MS),
                WakeMode::Idle => POLL_MS,
            };
            (tick_rem.min(mode_rem).as_millis() as u32).clamp(1, poll_cap)
        };
        let handles: [HANDLE; 2];
        let slice: &[HANDLE] = match (armed, change.as_ref()) {
            (true, Some(ev)) => {
                handles = [stop, ev.0];
                &handles
            }
            _ => core::slice::from_ref(&stop),
        };
        // SAFETY: every handle in `slice` is live for the duration of the wait.
        let r = unsafe { WaitForMultipleObjects(slice, false, timeout) };
        if r == WAIT_OBJECT_0 {
            break;
        }
        if slice.len() == 2 && r.0 == WAIT_OBJECT_0.0 + 1 {
            // Re-arm BEFORE calling `on_wake` so rapid writes during store reading are not missed.
            armed = match (key.as_ref(), change.as_ref()) {
                (Some(k), Some(ev)) => arm_notify(k, ev),
                _ => false,
            };
            if !armed {
                key = None;
            }
            let tick = last_tick.elapsed() >= tick_interval;
            if tick {
                last_tick = Instant::now();
            }
            last_refresh = Instant::now();
            let meter_due = mode != WakeMode::Idle || tick;
            if meter_due {
                last_meter = Instant::now();
            }
            mode = on_wake(Wake {
                refresh: true,
                heartbeat: tick,
                meters: meter_due,
            });
            continue;
        }
        if r != WAIT_TIMEOUT {
            // WAIT_FAILED / abandoned: never spin.
            break;
        }
        let tick = last_tick.elapsed() >= tick_interval;
        if tick {
            last_tick = Instant::now();
        }
        let meter_due = match mode {
            WakeMode::FastMeters => last_meter.elapsed() >= meter_interval || tick,
            WakeMode::WatchFrames => last_meter.elapsed() >= idle_watch_interval || tick,
            WakeMode::Idle => tick,
        };
        if meter_due {
            last_meter = Instant::now();
        }
        let poll_due = !armed && last_refresh.elapsed() >= poll_interval;
        let refresh = tick || poll_due;
        if refresh {
            last_refresh = Instant::now();
        }
        mode = on_wake(Wake {
            refresh,
            heartbeat: tick,
            meters: meter_due,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static WATCHER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const CTX: &str = "{26D96DA3-889A-428C-AF87-43F63C8EAB7A}";

    #[test]
    fn render_endpoint_maps_to_render_user_key() {
        let ep = "{0.0.0.00000000}.{aa67bc11-ccb8-46ee-9085-2dc42bda8005}";
        assert_eq!(
            user_key_path(ep, CTX).as_deref(),
            Some(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{aa67bc11-ccb8-46ee-9085-2dc42bda8005}\FxProperties\{26D96DA3-889A-428C-AF87-43F63C8EAB7A}\User"
            )
        );
    }

    #[test]
    fn capture_endpoint_maps_to_capture_user_key() {
        let p = user_key_path(
            "{0.0.1.00000000}.{b425b8fa-8e84-4283-8228-5b6458c6a845}",
            CTX,
        )
        .expect("capture path");
        assert!(p.contains(r"\Capture\{b425b8fa-8e84-4283-8228-5b6458c6a845}\"));
    }

    #[test]
    fn malformed_ids_are_rejected() {
        for id in [
            "",
            "{0.0.2.00000000}.{aa67bc11-ccb8-46ee-9085-2dc42bda8005}",
            "{0.0.0.00000000}.{aa67bc11}",
            "{0.0.0.00000000}.{aa67bc11-ccb8-46ee-9085-2dc42bda8005}\\..\\x",
            "{0.0.0.00000000}.{zz67bc11-ccb8-46ee-9085-2dc42bda8005}",
        ] {
            assert!(user_key_path(id, CTX).is_none(), "{id}");
        }
    }

    #[test]
    fn watcher_polls_without_a_key_and_stops_on_drop() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let _serial = WATCHER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let hits = Arc::new(AtomicU32::new(0));
        let h = Arc::clone(&hits);
        let w = Watcher::spawn(None, move |wake| {
            if wake.refresh {
                h.fetch_add(1, Ordering::Relaxed);
            }
            WakeMode::Idle
        })
        .expect("spawn");
        std::thread::sleep(std::time::Duration::from_millis(POLL_MS as u64 * 3));
        let before_drop = crate::THREADS_ALIVE.load(Ordering::Acquire);
        drop(w);
        assert!(before_drop >= 1);
        assert_eq!(
            crate::THREADS_ALIVE.load(Ordering::Acquire),
            before_drop - 1,
            "the watcher thread exits before drop returns"
        );
        let n = hits.load(Ordering::Relaxed);
        assert!(n >= 1, "poll fallback must wake the owner, got {n}");
        let after = hits.load(Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(POLL_MS as u64 * 2));
        assert_eq!(hits.load(Ordering::Relaxed), after, "no wakes after drop");
    }

    #[test]
    fn watcher_drop_detaches_a_stuck_callback_and_releases_its_thread_when_it_exits() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let _serial = WATCHER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let baseline = crate::THREADS_ALIVE.load(Ordering::Acquire);
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (s, f) = (Arc::clone(&started), Arc::clone(&finished));
        let watcher = Watcher::spawn(None, move |_| {
            s.store(true, Ordering::Release);
            // Longer than JOIN_WAIT_MS (2 s): Drop detaches instead of waiting forever.
            std::thread::sleep(Duration::from_millis(JOIN_WAIT_MS as u64 + 600));
            f.store(true, Ordering::Release);
            WakeMode::Idle
        })
        .expect("spawn");
        while !started.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let dropped_at = Instant::now();
        drop(watcher);
        assert!(
            !finished.load(Ordering::Acquire),
            "Drop must return within the bounded join while the callback is still stuck"
        );
        assert!(
            dropped_at.elapsed() < Duration::from_millis(JOIN_WAIT_MS as u64 + 500),
            "Drop waited past the bounded join"
        );
        // The detached watcher finishes its callback and releases its thread/Arc on its own.
        let deadline = Instant::now() + Duration::from_secs(4);
        while (!finished.load(Ordering::Acquire)
            || crate::THREADS_ALIVE.load(Ordering::Acquire) != baseline)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(finished.load(Ordering::Acquire));
        assert_eq!(crate::THREADS_ALIVE.load(Ordering::Acquire), baseline);
    }

    #[test]
    fn watchers_are_capped_and_drop_joins_every_thread() {
        use std::sync::atomic::Ordering;
        let _serial = WATCHER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let baseline = crate::THREADS_ALIVE.load(Ordering::Acquire);
        let mut spawned = Vec::new();
        // Two outputs and two microphones with a default and a RAW stream each are six (N3-3).
        const { assert!(MAX_WATCHERS >= 6) };
        for index in 0..MAX_WATCHERS {
            let watcher = Watcher::spawn(None, |_| WakeMode::Idle)
                .unwrap_or_else(|| panic!("watcher {index} should start under the cap"));
            spawned.push(watcher);
        }
        assert!(
            Watcher::spawn(None, |_| WakeMode::Idle).is_none(),
            "a watcher over the cap must be refused"
        );
        for watcher in spawned {
            drop(watcher);
        }
        assert_eq!(
            crate::THREADS_ALIVE.load(Ordering::Acquire),
            baseline,
            "dropping a watcher joins its thread before returning"
        );
        // Below the cap a new watcher spawns again and stops cleanly.
        let watcher = Watcher::spawn(None, |_| WakeMode::Idle).expect("spawn after drop");
        drop(watcher);
        assert_eq!(crate::THREADS_ALIVE.load(Ordering::Acquire), baseline);
    }
}
