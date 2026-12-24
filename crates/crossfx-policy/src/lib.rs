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
//! Four methods are ever called: `SetDefaultEndpoint`; `GetMixFormat` in the engine's live
//! check that the class and the layout are right (`crossfx-audio`'s `wasapi::live`), which reads an
//! endpoint's mix format through the interface and holds it to what `IAudioClient::GetMixFormat`
//! says; and `GetPropertyValue` and `SetPropertyValue` for the names of the virtual cable
//! ([`cable`]). The size of the vtable is asserted where the interface is declared.
//!
//! The two property methods take a `bFxStore` flag after the endpoint's ID: the effects' store, or
//! the endpoint's own. The crate and Microsoft's own forum (Q&A 669471) have it; EarTrumpet's
//! declaration and the older headers, which never call them, leave it out. Voxora
//! (`AudioEndpointNamingService.cs`), which names endpoints this way, found that without it the
//! call answers `S_OK` and changes nothing. So a write here is never believed: `cable` first reads
//! the property through the policy and holds it to the endpoint's public property store, and reads
//! the store again after it has written.
//!
//! Every call here changes or reads the machine's audio policy, so nothing in a test suite calls
//! it: the helper's and the engine's rules are tested through their own fakes, and this crate's
//! tests only check the declaration.

// Elsewhere the items the docs above name do not exist.
#![cfg(windows)]
#![deny(unsafe_code)]

pub mod cable;

use windows::Win32::Foundation::{E_OUTOFMEMORY, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    ERole, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCommunications, eConsole,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemAlloc, CoTaskMemFree};
use windows::Win32::System::Variant::{VT_BSTR, VT_LPWSTR};
use windows_core::{HRESULT, PCWSTR, PWSTR};

/// `IPolicyConfig` itself (crate docs), declared in a module of its own: the macro defines the
/// interface's vtable, its wrapper and the trait an implementation would implement, and only four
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
        pub(super) fn GetPropertyValue(
            &self,
            device: PCWSTR,
            fx_store: i32,
            key: *const PROPERTYKEY,
            value: *mut PROPVARIANT,
        ) -> HRESULT;
        pub(super) fn SetPropertyValue(
            &self,
            device: PCWSTR,
            fx_store: i32,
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

    /// The text of the property `key` in the own store of the endpoint `id`, read through the
    /// policy; "" for one that is not there.
    ///
    /// # Errors
    /// The `HRESULT` the policy answered with.
    #[allow(unsafe_code)]
    pub(crate) fn text(&self, id: &str, key: &PROPERTYKEY) -> windows_core::Result<String> {
        let id = wide(id);
        let mut value = PROPVARIANT::default();
        // SAFETY: the object is alive; `id` and `key` outlive the call; `value` is an empty variant
        // the callee fills, cleared by its own `Drop`.
        unsafe {
            self.0
                .GetPropertyValue(PCWSTR(id.as_ptr()), 0, key, &raw mut value)
        }
        .ok()?;
        Ok(text_of(&value))
    }

    /// Write `text` as the property `key` in the own store of the endpoint `id`. A success is only
    /// the policy's word for it (crate docs).
    ///
    /// # Errors
    /// The `HRESULT` the policy refused with.
    #[allow(unsafe_code)]
    pub(crate) fn set_text(
        &self,
        id: &str,
        key: &PROPERTYKEY,
        text: &str,
    ) -> windows_core::Result<()> {
        let id = wide(id);
        let mut value = string_variant(text)?;
        // SAFETY: the object is alive; `id`, `key` and `value`, a `VT_LPWSTR` that owns its string,
        // outlive the call, which copies what it keeps.
        unsafe {
            self.0
                .SetPropertyValue(PCWSTR(id.as_ptr()), 0, key, &raw mut value)
        }
        .ok()
    }
}

/// `text` as a `VT_LPWSTR`, the type the names of an endpoint have; its `Drop` frees the string.
#[allow(unsafe_code)]
fn string_variant(text: &str) -> windows_core::Result<PROPVARIANT> {
    let text = wide(text);
    let mut value = PROPVARIANT::default();
    // SAFETY: the allocation holds `text` with its NUL and is written whole before the variant
    // points at it; the tag and the pointer are set together, and `PropVariantClear`, the variant's
    // `Drop`, frees a `VT_LPWSTR` with `CoTaskMemFree`.
    unsafe {
        let copy = CoTaskMemAlloc(size_of_val(text.as_slice())).cast::<u16>();
        if copy.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        copy.copy_from_nonoverlapping(text.as_ptr(), text.len());
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = PWSTR(copy);
    }
    Ok(value)
}

/// The text a variant holds; "" for one that holds none.
///
/// Read by its tag, not with `PropVariantToStringAlloc`: that one, and `PROPVARIANT`'s own
/// conversions and comparison, are propsys.dll's, which is no KnownDLL. The driver helper links
/// this crate, runs elevated out of a folder of the setup's, and may import no such DLL (T-B6).
#[allow(unsafe_code)]
fn text_of(value: &PROPVARIANT) -> String {
    // SAFETY: `value` is a live variant, which keeps its string; the tag says which member of the
    // union is set, and a string that is there ends with a NUL. A BSTR has its length before it and
    // may be null, which reads as "".
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        match inner.vt {
            VT_LPWSTR if !inner.Anonymous.pwszVal.is_null() => {
                String::from_utf16_lossy(inner.Anonymous.pwszVal.as_wide())
            }
            VT_BSTR => String::from_utf16_lossy(&inner.Anonymous.bstrVal),
            _ => String::new(),
        }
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
    fn a_name_goes_into_a_variant_and_out_of_it() {
        for text in ["", "CrossFX Output", "Кабель — é 🎧"] {
            let value = string_variant(text).expect("memory for a name");
            assert_eq!(text_of(&value), text);
        }
        assert_eq!(text_of(&PROPVARIANT::default()), "");
    }

    #[test]
    #[allow(unsafe_code)]
    fn a_variant_is_read_by_its_tag() {
        // SAFETY: the tag and the member of the union are set together, and the variants' `Drop`
        // frees what they own: the BSTR; nothing of a null string or of a number.
        let (bstr, null, number) = unsafe {
            let mut bstr = PROPVARIANT::default();
            let inner = &mut *bstr.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new("CABLE Output".into());
            let mut null = PROPVARIANT::default();
            (*null.Anonymous.Anonymous).vt = VT_LPWSTR;
            let mut number = PROPVARIANT::default();
            let inner = &mut *number.Anonymous.Anonymous;
            inner.vt = windows::Win32::System::Variant::VT_UI4;
            inner.Anonymous.ulVal = 7;
            (bstr, null, number)
        };
        assert_eq!(text_of(&bstr), "CABLE Output");
        assert_eq!(text_of(&null), "");
        assert_eq!(text_of(&number), "");
    }

    #[test]
    fn the_roles_are_windows_roles() {
        assert_eq!(Role::Console.erole(), eConsole);
        assert_eq!(Role::Multimedia.erole(), eMultimedia);
        assert_eq!(Role::Communications.erole(), eCommunications);
    }
}
