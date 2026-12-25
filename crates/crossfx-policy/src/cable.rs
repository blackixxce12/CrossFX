//! The endpoints of VB-Audio's virtual cable and the writing of their names: the machine under
//! `crossfx_core::cable_names`, for the engine, the uninstall and the elevated helper.
//!
//! An endpoint's name is changed through `IPolicyConfig::SetPropertyValue` (crate docs), as the
//! Sound settings do, so the audio service itself keeps and announces it: nothing is written into
//! the registry behind its back and no service is restarted. Microsoft documents the name as the
//! user's to change and not a program's ("Friendly Names for Audio Endpoint Devices"), and the
//! endpoint's property store as read only for a program that is not elevated
//! (`IMMDevice::OpenPropertyStore`); whether the policy asks for an administrator is the machine's
//! to say, and its refusal is an ordinary answer here ([`Refusal::AccessDenied`]).
//!
//! **Never called by a test**: it changes the machine. The rules are tested in `crossfx-core`.

#![allow(unsafe_code)]

use std::path::PathBuf;

use crossfx_core::cable_names::{
    self, CableNames, ELEVATED_KEY, ELEVATED_VALUE, FILE, Journal, Lanes, Machine, Outcome,
    Refusal, Side, VbAudio, What, Wish,
};
use crossfx_core::{DeviceDirection, Settings};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstallDate, DEVPKEY_Device_Service, DEVPROPTYPE,
};
use windows::Win32::Foundation::{
    DEVPROPKEY, E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, PROPERTYKEY,
    WIN32_ERROR,
};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, EDataFlow, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW,
    RegFlushKey, RegGetValueW, RegSetValueExW,
};
use windows_core::{GUID, PCWSTR};

use crate::{PolicyConfig, text_of, wide};

/// `PKEY_Device_DeviceDesc`: an endpoint's own name.
const NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 2,
};
/// `PKEY_Device_FriendlyName`: name and adapter in one, which Windows makes of the two.
const SHOWN: PROPERTYKEY = PROPERTYKEY { pid: 14, ..NAME };
/// `PKEY_Device_EnumeratorName`: the bus.
const BUS: PROPERTYKEY = PROPERTYKEY { pid: 24, ..NAME };
/// The adapter's name in an endpoint's store; in no header.
const ADAPTER: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
    pid: 6,
};

const fn key(what: What) -> &'static PROPERTYKEY {
    match what {
        What::Name => &NAME,
        What::Adapter => &ADAPTER,
    }
}

fn refusal(error: &windows_core::Error) -> Refusal {
    if error.code() == E_ACCESSDENIED {
        Refusal::AccessDenied
    } else {
        Refusal::Failed(format!("{} (0x{:08X})", error.message(), error.code().0))
    }
}

/// The text of `key` in the public property store of `device`, opened for this read alone, so that
/// what is read is what Windows has now.
fn stored(device: &IMMDevice, key: &PROPERTYKEY) -> windows_core::Result<String> {
    // SAFETY: the device is alive; the store and the variant are owned by this frame.
    let value = unsafe { device.OpenPropertyStore(STGM_READ)?.GetValue(key) }?;
    Ok(text_of(&value))
}

fn enumerator() -> windows_core::Result<IMMDeviceEnumerator> {
    // SAFETY: no aggregation; the caller's thread is in an apartment.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// What the devnode behind an endpoint says.
#[derive(Default)]
struct Devnode {
    instance: String,
    service: Option<String>,
    hardware_ids: Vec<String>,
    installed: u64,
}

/// The devnode property `key` of `devnode`, as bytes; none when it cannot be read.
fn devnode_property(devnode: u32, key: &DEVPROPKEY) -> Vec<u8> {
    let mut kind = DEVPROPTYPE(0);
    // Longer than any service, id list or date a sound device has.
    let mut buffer = vec![0_u8; 4096];
    let mut size = 4096_u32;
    // SAFETY: `buffer` holds `size` bytes; the rest are locals that outlive the call.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            devnode,
            key,
            &raw mut kind,
            Some(buffer.as_mut_ptr()),
            &raw mut size,
            0,
        )
    };
    if result != CR_SUCCESS {
        return Vec::new();
    }
    buffer.truncate(size as usize);
    buffer
}

/// The strings of a NUL-separated wide buffer.
fn strings(bytes: &[u8]) -> Vec<String> {
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    words
        .split(|&word| word == 0)
        .take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// The driver's devnode behind the endpoint `id`.
fn devnode_of(id: &str) -> Option<Devnode> {
    let instance = wide(&format!(r"SWD\MMDEVAPI\{id}"));
    let (mut endpoint, mut parent) = (0_u32, 0_u32);
    let mut name = [0_u16; 201];
    // SAFETY: `instance` is NUL-terminated and outlives the call; the rest are locals, and each
    // devnode is used only when the call before gave it.
    let found = unsafe {
        CM_Locate_DevNodeW(
            &raw mut endpoint,
            PCWSTR(instance.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        ) == CR_SUCCESS
            && CM_Get_Parent(&raw mut parent, endpoint, 0) == CR_SUCCESS
            && CM_Get_Device_IDW(parent, &mut name, 0) == CR_SUCCESS
    };
    if !found {
        return None;
    }
    let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Some(Devnode {
        instance: String::from_utf16_lossy(name.get(..length).unwrap_or_default()),
        service: strings(&devnode_property(parent, &DEVPKEY_Device_Service))
            .into_iter()
            .next(),
        hardware_ids: strings(&devnode_property(parent, &DEVPKEY_Device_HardwareIds)),
        installed: devnode_property(parent, &DEVPKEY_Device_InstallDate)
            .try_into()
            .map_or(0, u64::from_le_bytes),
    })
}

/// The endpoints of VB-Audio's cables, active and disabled: known by the adapter's name, by VB-CABLE's
/// service and hardware id, and by `journals`, which say whose adapter's name was taken away. Never
/// one on a bus hardware is on, whatever it calls itself.
///
/// # Errors
/// When the endpoints cannot be listed.
pub fn sides(journals: &[&Journal]) -> windows_core::Result<Vec<Side>> {
    let enumerator = enumerator()?;
    let mut sides = Vec::new();
    for (flow, direction) in [
        (eRender, DeviceDirection::Output),
        (eCapture, DeviceDirection::Input),
    ] {
        sides.extend(
            devices(&enumerator, flow)?
                .iter()
                .filter_map(|device| side(device, direction, journals)),
        );
    }
    Ok(sides)
}

fn devices(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
) -> windows_core::Result<Vec<IMMDevice>> {
    let states = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
    // SAFETY: the enumerator is alive; the collection is owned by this frame, and every index is
    // below the count it gave.
    unsafe {
        let all = enumerator.EnumAudioEndpoints(flow, states)?;
        Ok((0..all.GetCount()?)
            .filter_map(|index| all.Item(index).ok())
            .collect())
    }
}

fn side(device: &IMMDevice, direction: DeviceDirection, journals: &[&Journal]) -> Option<Side> {
    // SAFETY: the device is alive; the string is ours, read once and freed once.
    let id = unsafe {
        let text = device.GetId().ok()?;
        let id = text.to_string().ok();
        CoTaskMemFree(Some(text.as_ptr().cast_const().cast()));
        id?
    };
    let bus = stored(device, &BUS).ok()?.to_ascii_uppercase();
    // "ROOT" is where a driver with no hardware lives; one that says nothing may be one too.
    if !(bus.is_empty() || bus == "ROOT" || bus == "SWD") {
        return None;
    }
    let adapter = stored(device, &ADAPTER).ok()?;
    let had = journals.iter().find_map(|journal| journal.adapter_of(&id));
    let devnode = devnode_of(&id).unwrap_or_default();
    let kind = cable_names::vb_audio(had.unwrap_or(&adapter)).or_else(|| {
        cable_names::is_vb_cable(devnode.service.as_deref(), &devnode.hardware_ids)
            .then_some(VbAudio::Cable)
    })?;
    Some(Side {
        name: stored(device, &NAME).ok()?,
        cable: if devnode.instance.is_empty() {
            had.unwrap_or(&adapter).to_owned()
        } else {
            devnode.instance
        },
        id,
        direction,
        adapter,
        standard: kind == VbAudio::Cable,
        installed: devnode.installed,
    })
}

/// Where a journal is kept.
enum Place {
    /// The user's file.
    User(Option<PathBuf>),
    /// `HKLM`, which only an administrator writes.
    Elevated,
}

/// Where the user's journal is; `None` where Windows names no such folder.
fn users_file() -> Option<PathBuf> {
    Settings::local_dir().map(|dir| dir.join(FILE))
}

/// The user's journal.
///
/// # Errors
/// When it is there and cannot be read: then nothing may be changed.
pub fn users_journal() -> Result<Journal, String> {
    let Some(path) = users_file() else {
        return Ok(Journal::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Journal::parse(&text).unwrap_or_else(|why| {
            log::warn!("{}: {why}; taken as no journal", path.display());
            Journal::default()
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Journal::default()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// The elevated helper's journal; empty where there is none, or it cannot be read.
#[must_use]
pub fn elevated_journal() -> Journal {
    let (path, value) = (wide(ELEVATED_KEY), wide(ELEVATED_VALUE));
    let mut size = 0_u32;
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY;
    // SAFETY: both names are NUL-terminated and outlive the calls; the first call only asks for the
    // size in bytes, and the second writes at most that many into a buffer that holds them.
    let text = unsafe {
        if RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            PCWSTR(value.as_ptr()),
            flags,
            None,
            None,
            Some(&raw mut size),
        )
        .is_err()
        {
            return Journal::default();
        }
        let mut buffer = vec![0_u16; (size as usize).div_ceil(2)];
        if RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            PCWSTR(value.as_ptr()),
            flags,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
        .is_err()
        {
            return Journal::default();
        }
        let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(buffer.get(..length).unwrap_or_default())
    };
    Journal::parse(&text).unwrap_or_else(|why| {
        log::warn!("the helper's journal of the cable's names: {why}");
        Journal::default()
    })
}

/// Keep the helper's journal, or remove its key when there is nothing to keep.
fn keep_elevated(journal: &Journal) -> Result<(), String> {
    let path = wide(ELEVATED_KEY);
    let done = |result: WIN32_ERROR| {
        result
            .ok()
            .map_err(|error| format!("HKLM\\{ELEVATED_KEY}: {}", error.message()))
    };
    let Some(text) = journal.render() else {
        // SAFETY: the name is NUL-terminated and outlives the call.
        let gone = unsafe {
            RegDeleteKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(path.as_ptr()),
                KEY_WOW64_64KEY.0,
                None,
            )
        };
        return if gone == ERROR_FILE_NOT_FOUND || gone == ERROR_PATH_NOT_FOUND {
            Ok(())
        } else {
            done(gone)
        };
    };
    let (value, text) = (wide(ELEVATED_VALUE), wide(&text));
    let mut opened = HKEY::default();
    // SAFETY: the names and the text are NUL-terminated and outlive the calls; `opened` is a local,
    // used only when it was opened and closed once.
    unsafe {
        done(RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            None,
            &raw mut opened,
            None,
        ))?;
        let bytes = std::slice::from_raw_parts(text.as_ptr().cast::<u8>(), text.len() * 2);
        let written = done(RegSetValueExW(
            opened,
            PCWSTR(value.as_ptr()),
            None,
            REG_SZ,
            Some(bytes),
        ))
        .and_then(|()| done(RegFlushKey(opened)));
        let _ = RegCloseKey(opened);
        written
    }
}

/// Windows, for `cable_names::carry_out`.
struct Endpoints {
    enumerator: IMMDeviceEnumerator,
    policy: PolicyConfig,
    place: Place,
}

impl Endpoints {
    fn new(place: Place) -> Result<Self, Refusal> {
        Ok(Self {
            enumerator: enumerator().map_err(|error| refusal(&error))?,
            policy: PolicyConfig::new().map_err(|error| refusal(&error))?,
            place,
        })
    }

    fn stored(&self, id: &str, key: &PROPERTYKEY) -> Result<String, Refusal> {
        let id = wide(id);
        // SAFETY: the enumerator is alive; `id` is NUL-terminated and outlives the call.
        unsafe { self.enumerator.GetDevice(PCWSTR(id.as_ptr())) }
            .and_then(|device| stored(&device, key))
            .map_err(|error| refusal(&error))
    }
}

impl Machine for Endpoints {
    fn keep(&mut self, journal: &Journal) -> Result<(), String> {
        match &self.place {
            Place::Elevated => keep_elevated(journal),
            Place::User(None) => Err("Windows names no local application data folder".to_owned()),
            Place::User(Some(path)) => match journal.render() {
                Some(text) => crossfx_core::atomic::write(path, text.as_bytes()),
                None => match std::fs::remove_file(path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                },
            }
            .map_err(|error| format!("{}: {error}", path.display())),
        }
    }

    fn read(&mut self, id: &str, what: What) -> Result<String, Refusal> {
        self.stored(id, key(what))
    }

    fn shown(&mut self, id: &str) -> Result<String, Refusal> {
        self.stored(id, &SHOWN)
    }

    /// Written only when the policy reads the property as the public store has it: an interface
    /// that means something else by these slots than what is declared is never written through.
    fn write(&mut self, id: &str, what: What, value: &str) -> Result<(), Refusal> {
        let key = key(what);
        let by_policy = self.policy.text(id, key).map_err(|error| refusal(&error))?;
        if by_policy != self.stored(id, key)? {
            return Err(Refusal::Failed(
                "Windows' policy interface does not read names as expected".to_owned(),
            ));
        }
        self.policy
            .set_text(id, key, value)
            .map_err(|error| refusal(&error))
    }
}

fn log_outcome(outcome: &Outcome) {
    for change in &outcome.changes {
        log::info!(
            "the virtual cable: {:?} of {} is now {:?}, was {:?}",
            change.what,
            change.id,
            change.to,
            change.from
        );
    }
    if let Some(refused) = &outcome.refused {
        log::warn!("the virtual cable's names: {refused}");
    }
}

/// Give the sides of the cables `lanes` stand on the names `wish` asks for, or put back what they
/// were, as this user; and how the names stand after it.
#[must_use]
pub fn apply(lanes: &Lanes, wish: Wish) -> CableNames {
    let refused = |refused: Refusal| {
        log::warn!("the virtual cable's names: {refused}");
        CableNames {
            refused: Some(refused),
            lanes: lanes.clone(),
            ..CableNames::default()
        }
    };
    let mut journal = match users_journal() {
        Ok(journal) => journal,
        Err(why) => return refused(Refusal::NoJournal(why)),
    };
    let elsewhere = elevated_journal();
    let before = match sides(&[&journal, &elsewhere]) {
        Ok(sides) => sides,
        Err(error) => return refused(refusal(&error)),
    };
    let steps = cable_names::plan(&journal, &elsewhere, &before, lanes, wish);
    if steps.is_empty() {
        return CableNames::of(&journal, &before, lanes);
    }
    let outcome = match Endpoints::new(Place::User(users_file())) {
        Ok(mut machine) => cable_names::carry_out(&mut journal, steps, &mut machine),
        Err(why) => Outcome {
            refused: Some(why),
            ..Outcome::default()
        },
    };
    log_outcome(&outcome);
    let after = sides(&[&journal, &elsewhere]).unwrap_or(before);
    CableNames {
        refused: outcome.refused,
        ..CableNames::of(&journal, &after, lanes)
    }
}

/// Put every name back that CrossFX gave, as this user: for the uninstall.
#[must_use]
pub fn restore() -> Outcome {
    let result = users_journal()
        .map_err(Refusal::NoJournal)
        .and_then(|journal| {
            thorough(
                journal,
                &elevated_journal(),
                &Lanes::default(),
                Wish::default(),
                Place::User(users_file()),
            )
        });
    finished(result)
}

/// [`apply`] and [`restore`] for the elevated helper, with its own journal: nothing but the names
/// `cable_names` has is ever written, and only on endpoints found here to be VB-Audio's.
#[must_use]
pub fn apply_elevated(lanes: &Lanes, wish: Wish) -> Outcome {
    finished(thorough(
        elevated_journal(),
        &Journal::default(),
        lanes,
        wish,
        Place::Elevated,
    ))
}

fn thorough(
    mut journal: Journal,
    elsewhere: &Journal,
    lanes: &Lanes,
    wish: Wish,
    place: Place,
) -> Result<Outcome, Refusal> {
    let sides = sides(&[&journal, elsewhere]).map_err(|error| refusal(&error))?;
    let steps = cable_names::plan_thorough(&journal, elsewhere, &sides, lanes, wish);
    if steps.is_empty() {
        return Ok(Outcome::default());
    }
    let mut machine = Endpoints::new(place)?;
    Ok(cable_names::carry_out(&mut journal, steps, &mut machine))
}

fn finished(result: Result<Outcome, Refusal>) -> Outcome {
    let outcome = result.unwrap_or_else(|refused| Outcome {
        refused: Some(refused),
        ..Outcome::default()
    });
    log_outcome(&outcome);
    outcome
}
