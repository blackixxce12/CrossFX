//! Windows' default-device policy (`IPolicyConfig`) and the default render endpoints, in a crate of
//! their own: the audio engine (`crossfx-audio`) and the driver helper (`crossfx-driver-setup.exe`)
//! both use them, and the helper must not link the engine and its DSP crates for it (driver design
//! rev 3 §3.2 item 5, rev 2 §3.7).
//!
//! Windows only: on every other target this library is empty.
//!
//! # IPolicyConfig
//!
//! The one undocumented interface. Making an endpoint the system's default has no public API:
//! the sound settings do it through `IPolicyConfig`, implemented by the `PolicyConfigClient` class
//! in `AudioSes.dll`, and so does every tool that switches the default device — the original's
//! `sndDevicesSetDeviceType` (`docs/spec/12-audio-io.md` §6), EarTrumpet, SoundSwitch. The original
//! asked for its Vista-era twin (`IPolicyConfigVista`, `568b9108-…`); this asks for the interface
//! Windows 7 and every Windows since implement. Checked against three public declarations, which
//! agree on all of it:
//!
//! * EarTrumpet, `EarTrumpet/Interop/MMDeviceAPI/IPolicyConfig.cs` (`IPolicyConfigWin7`, marked
//!   "Win7-Win8, W10_RS1-Present") and `PolicyConfigClient.cs`;
//! * the `PolicyConfig.h` LizardByte's Sunshine ships — EreTIk's widely copied declaration, whose
//!   Windows 7 GUIDs are the ones the original's own `PolicyConfig.h:23-26` carries;
//! * the `com-policy-config` crate (sidit77, MIT), a Rust port of the same header.
//!
//! So: class `870AF99C-171D-4F9E-AF0D-E63DF40C2BC9`, interface
//! `F8679F50-850A-41CF-9C72-430F290290C8`, and twelve methods after `IUnknown`'s in this order —
//! `GetMixFormat`, `GetDeviceFormat`, `ResetDeviceFormat`, `SetDeviceFormat`,
//! `GetProcessingPeriod`, `SetProcessingPeriod`, `GetShareMode`, `SetShareMode`,
//! `GetPropertyValue`, `SetPropertyValue`, `SetDefaultEndpoint(PCWSTR, ERole)`,
//! `SetEndpointVisibility` — which puts `SetDefaultEndpoint` in slot 13 of the vtable (EarTrumpet
//! declares the first eight as `Unused1`…`Unused8`).
//!
//! Only two methods are ever called: `SetDefaultEndpoint`, and `GetMixFormat` in the engine's live
//! check that the class and the layout are right (`crossfx-audio`'s `wasapi::live`), which reads an
//! endpoint's mix format through the interface and holds it to what `IAudioClient::GetMixFormat`
//! says; the size of the vtable is asserted where the interface is declared. The property methods
//! are declared with the parameters EarTrumpet and the header give them; the crate gives both a
//! `bFxStore` flag besides. Neither is called, and a slot's signature does not move the slots
//! after it.
//!
//! Every call here changes or reads the machine's audio policy, so nothing in a test suite calls
//! it: the helper's and the engine's rules are tested through their own fakes, and this crate's
//! tests only check the declaration.

// Elsewhere the items the docs above name do not exist.
#![cfg(windows)]
#![deny(unsafe_code)]

use windows::Win32::Media::Audio::{
    ERole, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCommunications, eConsole,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows_core::{HRESULT, PCWSTR};

/// `IPolicyConfig` itself (crate docs), declared in a module of its own: the macro defines the
/// interface's vtable, its wrapper and the trait an implementation would implement, and only two
/// of its methods are ever called.
#[allow(
    dead_code,
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    unsafe_code
)]
mod policy {
    use std::ffi::c_void;

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{ERole, WAVEFORMATEX};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows_core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR};

    /// `CLSID_PolicyConfigClient` (EarTrumpet's `PolicyConfigClient`).
    pub(super) const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9);

    #[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub(super) unsafe trait IPolicyConfig: IUnknown {
        pub(super) fn GetMixFormat(
            &self,
            device: PCWSTR,
            format: *mut *mut WAVEFORMATEX,
        ) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            device: PCWSTR,
            default: i32,
            format: *mut *mut WAVEFORMATEX,
        ) -> HRESULT;
        fn ResetDeviceFormat(&self, device: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            device: PCWSTR,
            endpoint: *mut WAVEFORMATEX,
            mix: *mut WAVEFORMATEX,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            device: PCWSTR,
            default: i32,
            default_period: *mut i64,
            minimum_period: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, device: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, device: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, device: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            device: PCWSTR,
            key: *const PROPERTYKEY,
            value: *mut PROPVARIANT,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            device: PCWSTR,
            key: *const PROPERTYKEY,
            value: *mut PROPVARIANT,
        ) -> HRESULT;
        pub(super) fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
    }

    // The vtable the macro lays out is the interface's: three `IUnknown` slots and twelve more.
    pub(super) const VTABLE_SLOTS_AFTER_IUNKNOWN: usize =
        (size_of::<IPolicyConfig_Vtbl>() - size_of::<IUnknown_Vtbl>()) / size_of::<usize>();
    const _: () = assert!(VTABLE_SLOTS_AFTER_IUNKNOWN == 12);
    const _: () = assert!(
        size_of::<IPolicyConfig_Vtbl>() == size_of::<IUnknown_Vtbl>() + 12 * size_of::<usize>()
    );
}

/// `ERROR_NOT_FOUND` as an `HRESULT`: what `GetDefaultAudioEndpoint` answers for a role with no
/// default endpoint.
const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32.cast_signed());

/// One of the three default roles Windows keeps per direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// `eConsole`.
    Console,
    /// `eMultimedia`.
    Multimedia,
    /// `eCommunications`.
    Communications,
}

impl Role {
    /// The `ERole` Windows takes for it.
    #[must_use]
    pub const fn erole(self) -> ERole {
        match self {
            Self::Console => eConsole,
            Self::Multimedia => eMultimedia,
            Self::Communications => eCommunications,
        }
    }
}

/// A NUL-terminated UTF-16 copy of `text`, for a `PCWSTR` parameter.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A mix format the policy allocated with `CoTaskMemAlloc` and handed over; freed when dropped
/// unless taken with [`MixFormatBuffer::into_raw`].
#[derive(Debug)]
pub struct MixFormatBuffer(*mut WAVEFORMATEX);

impl MixFormatBuffer {
    /// The format, for reading; valid while `self` lives.
    #[must_use]
    pub const fn as_ptr(&self) -> *const WAVEFORMATEX {
        self.0
    }

    /// Hand the allocation over: the caller frees it with `CoTaskMemFree`.
    #[must_use]
    pub fn into_raw(self) -> *mut WAVEFORMATEX {
        let pointer = self.0;
        std::mem::forget(self);
        pointer
    }
}

impl Drop for MixFormatBuffer {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: a `CoTaskMemAlloc`ed format this value owns, freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast_const().cast())) };
    }
}

/// The system's default-device policy (crate docs, "IPolicyConfig").
pub struct PolicyConfig(policy::IPolicyConfig);

impl PolicyConfig {
    /// The policy object. The calling thread must be in a COM apartment.
    ///
    /// # Errors
    /// When the class is not there, or does not have the interface — a Windows that changed it.
    #[allow(unsafe_code)]
    pub fn new() -> windows_core::Result<Self> {
        // SAFETY: no aggregation; the caller's thread is in an apartment. `CoCreateInstance` asks
        // the object for exactly this IID, so the pointer it returns has this vtable or the call
        // fails with `E_NOINTERFACE`.
        unsafe {
            CoCreateInstance::<_, policy::IPolicyConfig>(
                &policy::CLSID_POLICY_CONFIG_CLIENT,
                None,
                CLSCTX_ALL,
            )
        }
        .map(Self)
    }

    /// Make the endpoint `id` the default of its direction for `role`.
    ///
    /// # Errors
    /// The `HRESULT` the policy refused with.
    #[allow(unsafe_code)]
    pub fn set_default(&self, id: &str, role: ERole) -> windows_core::Result<()> {
        let id = wide(id);
        // SAFETY: the object is alive; `id` is NUL-terminated and outlives the call; `ERole` is
        // the `i32` the slot takes.
        unsafe { self.0.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role) }.ok()
    }

    /// The mix format of the endpoint `id`, read through the policy without changing anything.
    ///
    /// # Errors
    /// The `HRESULT` the policy answered with; `E_POINTER` for a success without a format.
    #[allow(unsafe_code)]
    pub fn mix_format(&self, id: &str) -> windows_core::Result<MixFormatBuffer> {
        let id = wide(id);
        let mut format: *mut WAVEFORMATEX = std::ptr::null_mut();
        // SAFETY: the object is alive; `id` outlives the call and `format` is a local the callee
        // fills with a `CoTaskMemAlloc`ed format, owned by the returned buffer.
        unsafe { self.0.GetMixFormat(PCWSTR(id.as_ptr()), &raw mut format) }.ok()?;
        if format.is_null() {
            return Err(windows::Win32::Foundation::E_POINTER.into());
        }
        Ok(MixFormatBuffer(format))
    }
}

/// The id of the default render endpoint for `role`; `None` when the role has none. The calling
/// thread must be in a COM apartment. Read only.
///
/// # Errors
/// The `HRESULT` the MMDevice API answered with, other than "no default".
#[allow(unsafe_code)]
pub fn default_render_endpoint(role: Role) -> windows_core::Result<Option<String>> {
    // SAFETY: no aggregation; the caller's thread is in an apartment.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
    // SAFETY: the enumerator is alive for the call.
    let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role.erole()) } {
        Ok(device) => device,
        Err(error) if error.code() == E_NOTFOUND => return Ok(None),
        Err(error) => return Err(error),
    };
    // SAFETY: the device is alive; the id is a `CoTaskMemAlloc`ed string handed to us, read once
    // and freed once.
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.as_ptr().cast_const().cast()));
        Ok(Some(text).filter(|t| !t.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_has_the_twelve_slots_of_the_public_declarations() {
        assert_eq!(policy::VTABLE_SLOTS_AFTER_IUNKNOWN, 12);
        assert_eq!(
            policy::CLSID_POLICY_CONFIG_CLIENT,
            windows_core::GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9)
        );
    }

    #[test]
    fn the_roles_are_windows_roles() {
        assert_eq!(Role::Console.erole(), eConsole);
        assert_eq!(Role::Multimedia.erole(), eMultimedia);
        assert_eq!(Role::Communications.erole(), eCommunications);
    }
}
