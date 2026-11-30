//! Whether this process runs elevated (driver design rev 2 §3.2.1: each mutating verb checks for
//! elevation itself and refuses without it, exit 10; the read-only `plan` and `status` do not ask
//! for it, and the helper's manifest is `asInvoker` so that they never raise a UAC prompt).
//!
//! Read only: the process token's `TokenElevation`.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::Refusal;

/// The process token's `TokenElevation`.
#[allow(unsafe_code)]
pub fn is_elevated() -> Result<bool, Refusal> {
    let system = |call: &'static str, error: &windows_core::Error| Refusal::System {
        call,
        code: error.code().0.cast_unsigned() & 0xFFFF,
    };
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process; the token handle is closed below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }
        .map_err(|error| system("OpenProcessToken", &error))?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0_u32;
    // SAFETY: `elevation` is a local of the size passed; the token is open for query.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            u32::try_from(size_of::<TOKEN_ELEVATION>()).unwrap_or(0),
            &raw mut size,
        )
    };
    // SAFETY: the token handle opened above, closed once.
    let _ = unsafe { CloseHandle(token) };
    read.map_err(|error| system("GetTokenInformation", &error))?;
    Ok(elevation.TokenIsElevated != 0)
}

/// [`is_elevated`] as a precondition of a mutating verb: [`Refusal::NotElevated`] without it.
pub fn require_elevated() -> Result<(), Refusal> {
    if is_elevated()? {
        Ok(())
    } else {
        Err(Refusal::NotElevated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_can_be_read() {
        // Read only; whichever it is here (the owner's shells run elevated), it is an answer.
        assert!(is_elevated().is_ok());
        match require_elevated() {
            Ok(()) => assert_eq!(is_elevated(), Ok(true)),
            Err(refusal) => {
                assert_eq!(refusal, Refusal::NotElevated);
                assert_eq!(refusal.exit_code(), 10);
            }
        }
    }
}
