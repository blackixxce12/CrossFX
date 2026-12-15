//! The real calls behind the first defaults (driver design rev 3 §3.2 item 9, D28): the default
//! render endpoints read and put back through `crossfx-policy` (the `IPolicyConfig` split), the
//! settle window over the MMDevice API's default-change notifications, the signed-in user of the
//! helper's own session and the user of its own token.
//!
//! **Never called by a test** (as [`crate::win`]): the rules are `crate::defaults`, tested through
//! `crate::fake`; this runs only in the helper the installers start.

#![allow(unsafe_code)]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossfx_core::fxvad::Role;
use crossfx_policy::PolicyConfig;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eRender,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountNameW, PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_INFO_CLASS,
    WTS_SESSION_INFOW, WTSActive, WTSDomainName, WTSEnumerateSessionsW, WTSFreeMemory,
    WTSQuerySessionInformationW, WTSUserName,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows_core::{PCWSTR, PWSTR};

use crate::os::{OsError, SessionUser};

/// `crossfx-policy`'s role for the record's.
const fn policy_role(role: Role) -> crossfx_policy::Role {
    match role {
        Role::Console => crossfx_policy::Role::Console,
        Role::Multimedia => crossfx_policy::Role::Multimedia,
        Role::Communications => crossfx_policy::Role::Communications,
    }
}

fn code_of(error: &windows_core::Error) -> u32 {
    error.code().0.cast_unsigned()
}

/// The default render endpoint of `role`, read only.
pub fn default_render(role: Role) -> Result<Option<String>, OsError> {
    crossfx_policy::default_render_endpoint(policy_role(role))
        .map_err(|e| OsError::new("GetDefaultAudioEndpoint", code_of(&e)))
}

/// `IPolicyConfig::SetDefaultEndpoint(id, role)`.
pub fn set_default_render(id: &str, role: Role) -> Result<(), OsError> {
    let policy = PolicyConfig::new()
        .map_err(|e| OsError::new("CoCreateInstance(PolicyConfig)", code_of(&e)))?;
    policy
        .set_default(id, policy_role(role).erole())
        .map_err(|e| OsError::new("SetDefaultEndpoint", code_of(&e)))
}

/// The settle window's listener: a signal for every render default change. Its methods run on
/// the system's threads and only send, which never blocks.
#[windows_core::implement(IMMNotificationClient)]
struct Listener {
    changes: mpsc::Sender<()>,
}

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows_core::Result<()> {
        if flow == eRender {
            let _ = self.changes.send(());
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows_core::Result<()> {
        Ok(())
    }
}

/// Wait until `changed` has not fired for `quiet`, at most `bound` from now; whether it settled.
fn wait_quiet(quiet: Duration, bound: Duration, mut changed: impl FnMut(Duration) -> bool) -> bool {
    let start = Instant::now();
    let mut last = start;
    loop {
        let now = Instant::now();
        let quiet_end = last + quiet;
        let bound_end = start + bound;
        if now >= quiet_end {
            return true;
        }
        if now >= bound_end {
            return false;
        }
        if changed(quiet_end.min(bound_end) - now) {
            last = Instant::now();
        }
    }
}

/// Rev 2 §3.7's settle window over the default-change notifications. Where the listener cannot
/// be registered, the three defaults are polled every 250 ms instead.
pub fn settle(quiet: Duration, bound: Duration) -> bool {
    // SAFETY: no aggregation; the thread is in the apartment `main_entry` entered.
    let enumerator: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
    let (sender, receiver) = mpsc::channel();
    let listener: IMMNotificationClient = Listener { changes: sender }.into();
    let registered = enumerator.as_ref().is_some_and(|enumerator| {
        // SAFETY: the enumerator and the listener are alive; unregistered below.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&listener) }.is_ok()
    });
    if registered {
        let settled = wait_quiet(quiet, bound, |wait| receiver.recv_timeout(wait).is_ok());
        if let Some(enumerator) = &enumerator {
            // SAFETY: the listener registered above, still alive.
            let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&listener) };
        }
        return settled;
    }
    let read = || Role::ALL.map(|role| default_render(role).ok().flatten());
    let mut seen = read();
    wait_quiet(quiet, bound, |wait| {
        std::thread::sleep(wait.min(Duration::from_millis(250)));
        let now = read();
        std::mem::replace(&mut seen, now) != seen
    })
}

/// A string of the current session (`WTSQuerySessionInformationW`); `None` when it cannot be read.
fn session_string(class: WTS_INFO_CLASS) -> Option<String> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0_u32;
    // SAFETY: out-pointers to locals; the buffer is the call's, freed once below.
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            class,
            &raw mut buffer,
            &raw mut bytes,
        )
    }
    .ok()?;
    if buffer.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string the call allocated.
    let text = unsafe { buffer.to_string() }.ok();
    // SAFETY: allocated by `WTSQuerySessionInformationW`, freed once.
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    text.map(|t| t.trim().to_owned())
}

/// The string form of `sid`; `None` when it cannot be converted.
fn sid_string(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    // SAFETY: a valid SID for the call; the string is ours to free.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }.ok()?;
    // SAFETY: a NUL-terminated string the call allocated with `LocalAlloc`.
    let sid = unsafe { text.to_string() }.ok();
    // SAFETY: allocated by `ConvertSidToStringSidW`, freed once.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    sid
}

/// The signed-in user of this process's session: its user and domain names, then
/// `LookupAccountNameW`.
pub fn session_user() -> SessionUser {
    let Some(user) = session_string(WTSUserName).filter(|u| !u.is_empty()) else {
        return SessionUser::Empty;
    };
    let name = match session_string(WTSDomainName).filter(|d| !d.is_empty()) {
        Some(domain) => format!("{domain}\\{user}"),
        None => user,
    };
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid_size = 0_u32;
    let mut domain_size = 0_u32;
    let mut kind = SID_NAME_USE::default();
    // SAFETY: a size query; `wide` outlives the call; the out-pointers are locals.
    let _ = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(wide.as_ptr()),
            None,
            &raw mut sid_size,
            None,
            &raw mut domain_size,
            &raw mut kind,
        )
    };
    if sid_size == 0 {
        return SessionUser::Unresolved(name);
    }
    let mut sid = vec![0_u64; (sid_size as usize).div_ceil(size_of::<u64>())];
    let mut domain = vec![0_u16; domain_size.max(1) as usize];
    // SAFETY: both buffers are at least the sizes the query gave and outlive the call.
    let found = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(wide.as_ptr()),
            Some(PSID(sid.as_mut_ptr().cast())),
            &raw mut sid_size,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_size,
            &raw mut kind,
        )
    };
    if found.is_err() {
        return SessionUser::Unresolved(name);
    }
    sid_string(PSID(sid.as_mut_ptr().cast()))
        .map_or(SessionUser::Unresolved(name), SessionUser::Sid)
}

/// The user SID of this process's own token.
pub fn token_user() -> Option<String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process, and an out-pointer to a local.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.ok()?;
    let mut needed = 0_u32;
    // SAFETY: a size query, no buffer: it fails with `ERROR_INSUFFICIENT_BUFFER`, the answer.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &raw mut needed) };
    // `TOKEN_USER` holds a pointer into the same buffer: allocated as `u64`s for its alignment.
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>()).max(1)];
    // SAFETY: `buffer` is at least `needed` bytes long and outlives the call.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &raw mut needed,
        )
    };
    // SAFETY: the token handle is ours, closed once.
    let _ = unsafe { CloseHandle(token) };
    read.ok()?;
    // SAFETY: the call above filled the buffer with a `TOKEN_USER` and its SID, suitably aligned.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

/// The session `process` runs in (`ProcessIdToSessionId`); `None` when Windows does not say.
pub fn session_of_process(process: u32) -> Option<u32> {
    let mut session = 0_u32;
    // SAFETY: an out-pointer to a local.
    unsafe { ProcessIdToSessionId(process, &raw mut session) }.ok()?;
    Some(session)
}

/// The session of this process itself.
pub fn own_session() -> Option<u32> {
    // SAFETY: no arguments.
    session_of_process(unsafe { GetCurrentProcessId() })
}

/// Every session of this machine and whether it is the active one (`WTSActive`, not disconnected
/// or idle), from `WTSEnumerateSessionsW`; `None` when the list cannot be read.
pub fn session_states() -> Option<Vec<(u32, bool)>> {
    let mut list: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0_u32;
    // SAFETY: out-pointers to locals; the list is the call's, freed once below.
    unsafe {
        WTSEnumerateSessionsW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &raw mut list,
            &raw mut count,
        )
    }
    .ok()?;
    if list.is_null() {
        return None;
    }
    // SAFETY: `count` entries the call allocated, read before they are freed.
    let states = unsafe { std::slice::from_raw_parts(list, count as usize) }
        .iter()
        .map(|session| (session.SessionId, session.State == WTSActive))
        .collect();
    // SAFETY: allocated by `WTSEnumerateSessionsW`, freed once.
    unsafe { WTSFreeMemory(list.cast()) };
    Some(states)
}
