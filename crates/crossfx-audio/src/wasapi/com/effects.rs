//! The effects Windows and the devices' makers apply, asked of Windows (`super::super::enhancers`).
//!
//! Read only, with no stream opened and no DLL of an effect loaded: the `Windows.Media` classes,
//! the endpoints' keys under `HKLM`, the version information of the effects' files, and Dolby's own
//! settings files. Called on a
//! worker thread in the multithreaded apartment, never on the control thread.

use std::io::Read as _;
use std::path::PathBuf;

use crossfx_core::enhancers::dolby;
use crossfx_core::enhancers::names::EffectFile;
use crossfx_core::fxvad::RegValue;
use windows::Media::Audio::{AudioEffectsPackConfiguration, SpatialAudioDeviceConfiguration};
use windows::Media::AudioProcessing;
use windows::Media::Effects::AudioEffectsManager;
use windows::Media::Render::AudioRenderCategory;
use windows::Win32::Foundation::{ERROR_SUCCESS, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    FILE_VER_GET_NEUTRAL, GetDriveTypeW, GetFileVersionInfoExW, GetFileVersionInfoSizeExW,
    VerQueryValueW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_BINARY, REG_DWORD, REG_VALUE_TYPE,
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows_core::{HSTRING, IUnknown, PCWSTR, PWSTR};

use super::install::{ENDPOINTS_KEY, raw, value, wide};
use crate::wasapi::enhancers::EffectsSource;

/// `PKEY_FX_*` (`audioenginebaseapo.h`): the effects registered on an endpoint, as one CLSID each
/// (1, 2, 5, 6, 7) or as a list (13, 14, 15); in an effects pack, value 27 is its name.
const FX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";
const FX_VALUES: [u32; 8] = [1, 2, 5, 6, 7, 13, 14, 15];

/// `PKEY_AudioEndpoint_Disable_SysFx`.
const DISABLE_SYSFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

/// The switches of loudness equalization among an endpoint's effect properties: Realtek's, and the
/// one of Windows' own effect.
const REALTEK_LOUDNESS: &str = "{e0a941a0-88a2-4df5-8d6b-dd20bb06e8fb},4";
const WINDOWS_LOUDNESS: &str = "{fc52a749-4be9-4510-896e-966ba6525980},3";

/// `PKEY_AudioEndpoint_FormFactor`, and its `Speakers`.
const FORM_FACTOR: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},0";
const SPEAKERS: u32 = 1;

/// The hardware ID of the device an endpoint belongs to (`DEVPKEY_Device_MatchingDeviceId`).
const HARDWARE_ID: &str = "{a8b865dd-2e3d-4094-ad97-e593a70c75d6},8";

/// The most read of one settings file of a maker's: the largest tuning known is 0.1 MB.
const MOST_SETTINGS: u64 = 4 << 20;

/// Where Windows keeps its effects packs, under `HKLM`.
const PACKS_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\EffectsPacks";

/// Voice Clarity's pack, by its name: its ID is not documented.
const VOICE_CLARITY: &str = "VocaEffectPack";

/// `DRIVE_FIXED` (`GetDriveTypeW`).
const DRIVE_FIXED: u32 = 3;

/// The most version information read of one file.
const MOST_VERSION_INFO: u32 = 1 << 20;

/// Windows itself.
pub(crate) struct WindowsEffects;

impl EffectsSource for WindowsEffects {
    fn spatial(&self, path: &str) -> Option<(bool, String)> {
        has("Windows.Media.Audio.SpatialAudioDeviceConfiguration")?;
        let read = || -> windows_core::Result<(bool, String)> {
            let device = SpatialAudioDeviceConfiguration::GetForDeviceId(&path.into())?;
            Ok((
                device.IsSpatialAudioSupported()?,
                device.ActiveSpatialAudioFormat()?.to_string_lossy(),
            ))
        };
        known("spatial sound", path, read())
    }

    fn kinds(&self, path: &str) -> Option<Vec<i32>> {
        has("Windows.Media.Effects.AudioEffectsManager")?;
        let read = || -> windows_core::Result<Vec<i32>> {
            let effects = AudioEffectsManager::CreateAudioRenderEffectsManagerWithMode(
                &path.into(),
                AudioRenderCategory::Media,
                AudioProcessing::Default,
            )?
            .GetAudioRenderEffects()?;
            (0..effects.Size()?)
                .map(|at| Ok(effects.GetAt(at)?.AudioEffectType()?.0))
                .collect()
        };
        known("effects", path, read())
    }

    fn installed(&self, id: &str) -> Vec<EffectFile> {
        let Some(key) = fx_properties(id) else {
            return Vec::new();
        };
        let mut classes: Vec<String> = Vec::new();
        for class in FX_VALUES
            .iter()
            .filter_map(|at| value(&key, &format!("{FX},{at}")))
            .flat_map(class_ids)
        {
            if !classes.contains(&class) {
                classes.push(class);
            }
        }
        classes
            .iter()
            .filter_map(|class| effect_file(class))
            .collect()
    }

    fn levels_volume(&self, id: &str, product: &str) -> Option<bool> {
        // Windows' own effect is no product, so it is asked about along with every one.
        let windows = loudness_switches(id, WINDOWS_LOUDNESS);
        if windows.iter().any(|on| *on != Some(false)) {
            return windows.contains(&Some(true)).then_some(true);
        }
        match product {
            "Dolby" => dolby_levels_volume(id),
            "Realtek" => {
                let realtek = loudness_switches(id, REALTEK_LOUDNESS);
                match (realtek.contains(&Some(true)), realtek.contains(&None)) {
                    (true, _) => Some(true),
                    (_, true) => None,
                    // Off where a driver keeps the switch, and not known where none does.
                    _ => (!realtek.is_empty() || !windows.is_empty()).then_some(false),
                }
            }
            _ => None,
        }
    }

    fn enhancements_disabled(&self, id: &str) -> Option<bool> {
        match value(&fx_properties(id)?, DISABLE_SYSFX)? {
            RegValue::Dword(disabled) => Some(disabled != 0),
            _ => None,
        }
    }

    fn voice_clarity_pack(&self) -> Option<String> {
        subkeys(PACKS_KEY).into_iter().find(|pack| {
            let name = value(&format!(r"{PACKS_KEY}\{pack}"), &format!("{FX},27"));
            match name {
                Some(RegValue::Sz(name)) => name.contains(VOICE_CLARITY),
                Some(RegValue::MultiSz(names)) => {
                    names.iter().any(|name| name.contains(VOICE_CLARITY))
                }
                _ => false,
            }
        })
    }

    fn pack_status(&self, pack: &str, path: &str) -> Option<i32> {
        has("Windows.Media.Audio.AudioEffectsPackConfiguration")?;
        let status = AudioEffectsPackConfiguration::GetForDeviceId(&pack.into(), &path.into())
            .and_then(|configuration| configuration.Status());
        known("Voice Clarity", path, status).map(|status| status.0)
    }
}

/// Whether Dolby levels the volume of the output `id`, by its own files ([`dolby`]).
fn dolby_levels_volume(id: &str) -> Option<bool> {
    let data = std::env::var_os("ProgramData")?;
    let runtime = settings_text(&PathBuf::from(data).join(r"Dolby\DAX3\Runtime.xml"))?;
    let (_, guid) = id.rsplit_once('.')?;
    let tunings = match dolby::peripheral(&runtime) {
        Some((device, tuning)) if device.eq_ignore_ascii_case(guid) => {
            vec![settings_text(&PathBuf::from(local_path(tuning)?))?]
        }
        _ => {
            let properties = format!(r"{ENDPOINTS_KEY}\Render\{guid}\Properties");
            // The tunings by the device's hardware ID are for the laptop's own speakers.
            if value(&properties, FORM_FACTOR) != Some(RegValue::Dword(SPEAKERS)) {
                return None;
            }
            let RegValue::Sz(hardware) = value(&properties, HARDWARE_ID)? else {
                return None;
            };
            tunings(&dolby::tuning_file(&hardware)?)?
        }
    };
    dolby::levels_volume(&runtime, &tunings)
}

/// Dolby's tuning files whose names begin with `name`, of every version of its driver kept here.
fn tunings(name: &str) -> Option<Vec<String>> {
    let kernel = PathBuf::from(local_path("kernel32.dll")?);
    let drivers = kernel.parent()?.join(r"DriverStore\FileRepository");
    let begins = |entry: &std::fs::DirEntry, with: &str| {
        let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
        name.starts_with(&with.to_ascii_uppercase())
    };
    let mut tunings = Vec::new();
    for driver in std::fs::read_dir(drivers).ok()?.flatten() {
        if !begins(&driver, "dax3_ext") || !driver.path().is_dir() {
            continue;
        }
        for file in std::fs::read_dir(driver.path()).ok()?.flatten() {
            if begins(&file, name) {
                tunings.push(settings_text(&file.path())?);
            }
        }
    }
    Some(tunings)
}

/// A maker's settings file as text. `None` for one that is not there, or larger than any of them.
fn settings_text(path: &std::path::Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MOST_SETTINGS + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MOST_SETTINGS).then_some(())?;
    match bytes.strip_prefix(&[0xFF, 0xFE]) {
        Some(wide) => {
            let words = wide.as_chunks::<2>().0.iter().copied();
            String::from_utf16(&words.map(u16::from_le_bytes).collect::<Vec<_>>()).ok()
        }
        None => String::from_utf8(bytes).ok(),
    }
}

/// The loudness equalization switch `name` of the output `id` in every place that an effect's
/// settings may be in and that has it: on or off, or `None` for one that does not read as either.
fn loudness_switches(id: &str, name: &str) -> Vec<Option<bool>> {
    let Some(fx) = fx_properties(id) else {
        return Vec::new();
    };
    let mut places = vec![fx.clone()];
    for context in subkeys(&fx) {
        let context = format!(r"{fx}\{context}");
        places.extend(["Default", "User", "Volatile"].map(|kept| format!(r"{context}\{kept}")));
        places.push(context);
    }
    places
        .iter()
        .filter_map(|place| raw(place, name))
        .map(|(kind, bytes)| switch(kind, &bytes))
        .collect()
}

/// A switch as a driver keeps it: a number, or a `VT_BOOL` as Windows writes a property's bytes.
fn switch(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<bool> {
    match (kind, bytes) {
        (REG_DWORD, [a, b, c, d]) => Some([a, b, c, d] != [&0; 4]),
        (REG_BINARY, [0x0B, 0, _, _, _, _, _, _, low, high, ..]) => Some([low, high] != [&0; 2]),
        _ => None,
    }
}

/// An answer, or one debug line and nothing known.
fn known<T>(what: &str, path: &str, answer: windows_core::Result<T>) -> Option<T> {
    answer
        .map_err(|error| log::debug!("{path}: {what}: {error}"))
        .ok()
}

/// Whether this Windows has the runtime class `class`. Asked before the `windows` crate is: for a
/// class that is not registered (the older Windows 10) it would look for a DLL named after the
/// class's namespace, CrossFX's own folder first, where a download folder may hold anything.
#[allow(unsafe_code)]
fn has(class: &str) -> Option<()> {
    // SAFETY: the thread is in an apartment; the factory returned is owned and released here.
    unsafe { RoGetActivationFactory::<IUnknown>(&HSTRING::from(class)) }
        .map_err(|error| log::debug!("{class}: {error}"))
        .ok()
        .map(drop)
}

/// The key of the playback endpoint `id`'s effects.
fn fx_properties(id: &str) -> Option<String> {
    let (_, guid) = id.rsplit_once('.')?;
    Some(format!(r"{ENDPOINTS_KEY}\Render\{guid}\FxProperties"))
}

/// The class IDs a value names, one or a list, those that are class IDs.
fn class_ids(value: RegValue) -> Vec<String> {
    let mut ids = match value {
        RegValue::Sz(id) => vec![id],
        RegValue::MultiSz(ids) => ids,
        _ => Vec::new(),
    };
    // Nothing that could name another key when it is put into a path.
    ids.retain(|id| {
        id.len() == 38
            && id.starts_with('{')
            && id.ends_with('}')
            && id[1..37]
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b'-')
    });
    ids
}

/// The file of the effect of class `class`, as the machine's classes have it (the audio engine
/// takes no user's), with its version information. `None` without a file on a local disk.
fn effect_file(class: &str) -> Option<EffectFile> {
    let key = format!(r"SOFTWARE\Classes\CLSID\{class}\InprocServer32");
    let RegValue::Sz(server) = value(&key, "")? else {
        return None;
    };
    let path = local_path(&server)?;
    let (company, product) = version_names(&path).unwrap_or_default();
    Some(EffectFile {
        path,
        company,
        product,
    })
}

/// A server's path as it can be read without leaving this machine: a full path on a fixed disk,
/// or a bare file name, which is System32's.
#[allow(unsafe_code)]
fn local_path(server: &str) -> Option<String> {
    let server = server.trim().trim_matches('"');
    if !server.is_empty() && !server.contains(['\\', '/', ':']) {
        let mut buffer = [0_u16; MAX_PATH as usize];
        // SAFETY: a buffer of this frame, its length with it.
        let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
        let folder = buffer.get(..length).filter(|folder| !folder.is_empty())?;
        let path = PathBuf::from(String::from_utf16(folder).ok()?).join(server);
        return path.to_str().map(str::to_owned);
    }
    let root = drive_root(server)?;
    // SAFETY: a NUL-terminated wide string that outlives the call.
    let drive = unsafe { GetDriveTypeW(PCWSTR(wide(&root).as_ptr())) };
    (drive == DRIVE_FIXED).then(|| server.to_owned())
}

/// The root of a full path with a drive letter: never a network or device path.
fn drive_root(path: &str) -> Option<String> {
    match path.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => path.get(..3).map(str::to_owned),
        _ => None,
    }
}

/// The company and the product the file at `path` names. Its resources are read; it is not loaded
/// as a program.
#[allow(unsafe_code)]
fn version_names(path: &str) -> Option<(String, String)> {
    let path = wide(path);
    let path = PCWSTR(path.as_ptr());
    let mut unused = 0;
    // SAFETY: `path` is a NUL-terminated wide string that outlives both calls; `info` holds `size`
    // bytes.
    let info = unsafe {
        let size = GetFileVersionInfoSizeExW(FILE_VER_GET_NEUTRAL, path, &raw mut unused);
        if size == 0 || size > MOST_VERSION_INFO {
            return None;
        }
        let mut info = vec![0_u8; size as usize];
        GetFileVersionInfoExW(
            FILE_VER_GET_NEUTRAL,
            path,
            None,
            size,
            info.as_mut_ptr().cast(),
        )
        .ok()?;
        info
    };
    let (translations, bytes) = version_value(&info, r"\VarFileInfo\Translation")?;
    if bytes < 4 {
        return None;
    }
    // SAFETY: `version_value` answers with a pointer into `info`, `bytes` of it, at least four: a
    // language and a code page.
    let (language, code_page) = unsafe {
        let pair = translations.cast::<u16>();
        (pair.read_unaligned(), pair.add(1).read_unaligned())
    };
    let text = |name: &str| -> String {
        let query = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\{name}");
        let Some((text, length)) = version_value(&info, &query) else {
            return String::new();
        };
        // SAFETY: a string's length is in characters; they lie in `info`, which `VerQueryValueW`
        // checked, and are copied out one by one.
        let words: Vec<u16> = (0..length as usize)
            .map(|at| unsafe { text.cast::<u16>().add(at).read_unaligned() })
            .take_while(|word| *word != 0)
            .collect();
        String::from_utf16_lossy(&words)
    };
    Some((text("CompanyName"), text("ProductName")))
}

/// The value `query` of a file's version information: where it starts in `info`, and its length.
/// A value that would not lie wholly in `info` is none.
#[allow(unsafe_code)]
fn version_value(info: &[u8], query: &str) -> Option<(*const u8, u32)> {
    let text = wide(query);
    let mut start = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: `info` is a block `GetFileVersionInfoExW` filled; `text` a NUL-terminated wide
    // string; `start` and `length` locals.
    let found = unsafe {
        VerQueryValueW(
            info.as_ptr().cast(),
            PCWSTR(text.as_ptr()),
            &raw mut start,
            &raw mut length,
        )
    };
    // A string's length counts characters, the translations' bytes.
    let size = if query.starts_with(r"\StringFileInfo") {
        (length as usize).checked_mul(2)?
    } else {
        length as usize
    };
    let start = start.cast::<u8>().cast_const();
    let offset = (start as usize).checked_sub(info.as_ptr() as usize)?;
    (found.as_bool() && length > 0 && offset.checked_add(size)? <= info.len())
        .then_some((start, length))
}

/// The names of the keys under `HKLM\<key>`; none when it cannot be opened.
#[allow(unsafe_code)]
fn subkeys(key: &str) -> Vec<String> {
    let key = wide(key);
    let mut open = HKEY::default();
    // SAFETY: `key` is a NUL-terminated wide string that outlives the call; `open` a local.
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            None,
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut open,
        )
    };
    if result != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names = Vec::new();
    for at in 0.. {
        let mut name = [0_u16; 256];
        let mut length = 256;
        // SAFETY: the key is open; `name` holds `length` characters, the longest a key's name and
        // its terminator can be.
        let result = unsafe {
            RegEnumKeyExW(
                open,
                at,
                Some(PWSTR(name.as_mut_ptr())),
                &raw mut length,
                None,
                None,
                None,
                None,
            )
        };
        if result != ERROR_SUCCESS {
            break;
        }
        names.extend(name.get(..length as usize).map(String::from_utf16_lossy));
    }
    // SAFETY: the key opened above, closed once.
    let _ = unsafe { RegCloseKey(open) };
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the apartment: no class is asked for.
    #[test]
    #[allow(unsafe_code)]
    fn the_apartment_outlives_the_thread_that_read() {
        use windows::Win32::System::Com::{
            APTTYPE, APTTYPE_MTA, APTTYPEQUALIFIER, CoGetApartmentType,
        };
        std::thread::spawn(|| {
            super::super::keep_apartment().expect("the apartment is kept");
        })
        .join()
        .expect("the thread that read");
        // A thread that joined nothing is in the multithreaded apartment while there is one.
        let (result, kind) = std::thread::spawn(|| {
            let (mut kind, mut qualifier) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
            // SAFETY: two locals to write to.
            let result = unsafe { CoGetApartmentType(&raw mut kind, &raw mut qualifier) };
            (result, kind)
        })
        .join()
        .expect("another thread");
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(kind, APTTYPE_MTA);
    }

    #[test]
    fn a_switch_is_a_number_or_a_property_of_its_type() {
        let property = |low: u8| [0x0B, 0, 0, 0, 1, 0, 0, 0, low, low, 0, 0];
        assert_eq!(switch(REG_DWORD, &[0; 4]), Some(false));
        assert_eq!(switch(REG_DWORD, &[1, 0, 0, 0]), Some(true));
        assert_eq!(switch(REG_BINARY, &property(0)), Some(false));
        assert_eq!(switch(REG_BINARY, &property(0xFF)), Some(true));
        assert_eq!(switch(REG_BINARY, &[0x41, 0, 0, 0, 1, 0, 0, 0, 0, 0]), None);
        assert_eq!(switch(REG_BINARY, &[]), None);
    }

    #[test]
    fn class_ids_are_read_from_a_string_and_from_a_list_and_nothing_else_is_one() {
        let id = "{62dc1a93-ae24-464c-a43e-452f824c4250}";
        assert_eq!(class_ids(RegValue::Sz(id.to_owned())), [id]);
        let list = [id, "", r"{..\..\..\somewhere\else-------------}", "x", id];
        assert_eq!(
            class_ids(RegValue::MultiSz(list.map(str::to_owned).to_vec())),
            [id, id]
        );
        let long = "я".repeat(19);
        assert!(class_ids(RegValue::Sz(long)).is_empty());
        assert!(class_ids(RegValue::Dword(1)).is_empty());
    }

    #[test]
    fn only_a_path_with_a_drive_is_one_on_this_machine() {
        assert_eq!(drive_root(r"C:\a\b.dll").as_deref(), Some(r"C:\"));
        for path in [
            r"\\server\share\a.dll",
            r"\\?\C:\a.dll",
            "C:a.dll",
            r"\a.dll",
            "",
            "я:\\a",
        ] {
            assert_eq!(drive_root(path), None, "{path}");
        }
        assert_eq!(local_path(r"\\server\share\a.dll"), None);
        assert_eq!(local_path(r"..\a.dll"), None);
        assert_eq!(local_path(""), None);
    }

    #[test]
    fn the_version_information_of_a_windows_file_names_microsoft() {
        let path = local_path("kernel32.dll").expect("System32");
        let (company, product) = version_names(&path).expect("version information");
        assert!(company.contains("Microsoft"), "{company}");
        assert!(product.contains("Windows"), "{product}");
        assert_eq!(version_names(r"C:\no\such\file.dll"), None);
    }
}
