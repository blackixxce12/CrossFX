//! What the probe and the recording check share: the probe's device, and how its endpoint is found
//! among the machine's. The check records from that endpoint and no other, and neither program
//! ever changes a default device or any other setting.

#![allow(dead_code)] // Each of the two uses its part.

use crossfx_usbmic::Identity;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_core::{GUID, PWSTR};

/// pid.codes' id for private testing. IT MUST NEVER BE IN A RELEASE: it is nobody's, any other
/// experiment may have it as well, and its terms forbid giving it to others
/// (<https://pid.codes/1209/0001/>). A released CrossFX needs a product id of its own, which is
/// why the library has none and takes the caller's.
pub const VENDOR: u16 = 0x1209;
pub const PRODUCT: u16 = 0x0001;

/// The name the product is to have, so that the probe shows how Windows makes use of it.
pub const NAME: &str = "CrossFX Microphone";

pub fn identity() -> Identity {
    Identity {
        vendor: VENDOR,
        product: PRODUCT,
        release: 0x0130,
        manufacturer: "CrossFX".into(),
        name: NAME.into(),
        // Always the same: the endpoint's ID is to outlast a run.
        serial: "C0F500000001".into(),
    }
}

/// An active recording endpoint.
pub struct Endpoint {
    pub device: IMMDevice,
    pub id: String,
    pub name: String,
    /// The device path behind it, `{1}.USB\VID_...`; empty when Windows does not say.
    pub path: String,
}

impl Endpoint {
    /// Whether this is the probe's: by its name, and by the ids in its path where there is one.
    pub fn is_probes(&self) -> bool {
        let ids = format!("VID_{VENDOR:04X}&PID_{PRODUCT:04X}");
        self.name.contains(NAME)
            && (self.path.is_empty() || self.path.to_uppercase().contains(&ids))
    }
}

/// Start COM on this thread, for good.
pub fn start_com() -> windows_core::Result<()> {
    // SAFETY: the process ends with the thread still in the apartment, which is allowed.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()
}

fn take(text: PWSTR) -> String {
    // SAFETY: called with strings COM has just allocated for us; freed once, after the copy.
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

/// The machine's active recording endpoints.
pub fn endpoints() -> windows_core::Result<Vec<Endpoint>> {
    /// The endpoint's device path. The key has no name in the SDK; `mmsys.cpl` reads it too.
    const PATH: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xB3F8_FA53_0004_438E_9003_51A4_6E13_9BFC),
        pid: 2,
    };
    // SAFETY: COM is started on this thread; every interface and string is owned by the frame that
    // got it, and every pointer passed is a local's or a constant's.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut endpoints = Vec::new();
        for index in 0..list.GetCount()? {
            let device = list.Item(index)?;
            let store = device.OpenPropertyStore(STGM_READ)?;
            let text = |key: &PROPERTYKEY| {
                store
                    .GetValue(key)
                    .and_then(|value| PropVariantToStringAlloc(&raw const value))
                    .map(take)
                    .unwrap_or_default()
            };
            endpoints.push(Endpoint {
                id: take(device.GetId()?),
                name: text(&PKEY_Device_FriendlyName),
                path: text(&PATH),
                device,
            });
        }
        Ok(endpoints)
    }
}

/// The integrity level this program runs at, by name: U-1 asks for an ordinary one, "medium".
pub fn integrity() -> &'static str {
    const UNKNOWN: &str = "unknown";
    // Words, for the structure's alignment; the label is a pointer, a few flags and a short SID.
    let mut label = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the token is closed once; the buffer is as long as said and outlives the pointers
    // into it that the label holds.
    let level = unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token).is_err() {
            return UNKNOWN;
        }
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(label.as_mut_ptr().cast()),
            size_of_val(&label) as u32,
            &raw mut length,
        );
        let _ = CloseHandle(token);
        if read.is_err() {
            return UNKNOWN;
        }
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        *GetSidSubAuthority(sid, u32::from(count).saturating_sub(1))
    };
    match level {
        0..0x1000 => "untrusted",
        0x1000..0x2000 => "low",
        0x2000..0x3000 => "medium",
        0x3000..0x4000 => "high",
        _ => "system",
    }
}

/// The value after an option, or why there is none.
pub fn value<T: std::str::FromStr>(
    option: &str,
    arguments: &mut impl Iterator<Item = String>,
) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    let text = arguments
        .next()
        .ok_or_else(|| format!("{option} needs a value"))?;
    text.parse()
        .map_err(|error| format!("{option} {text}: {error}"))
}
