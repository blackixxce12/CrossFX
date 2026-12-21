//! The configuration manager's word on the devnodes behind the endpoints (the driver design §4.3,
//! rev 2 §4.3): read only, without elevation, through `cfgmgr32`.
//!
//! An endpoint `{0.0.0.00000000}.{…}` is the software device `SWD\MMDEVAPI\{0.0.0.00000000}.{…}`,
//! whose parent is the driver's devnode (`ROOT\MEDIA\0000` for FxSound's). [`parent_of`] reads that
//! parent's bound service and ids, which the driver's classifier decides on
//! (`crossfx_core::fxvad::classify`); [`driver_devnodes`] finds every present devnode of FxSound
//! LLC's drivers, with what provenance and state need: its problem code, its first-install time and
//! CrossFX's tag. Nothing here writes anything.
//!
//! The decoding of the property buffers is pure ([`strings`], [`string_list`], [`filetime`],
//! [`uint32`]) and tested on fixtures; the calls themselves are exercised read-only by the live
//! checks (`super::live`, T-I2).

use crossfx_core::fxvad::{self, DeviceFacts, Tag, TagRead};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT,
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CM_PROB, CONFIGRET, CR_ACCESS_DENIED, CR_BUFFER_SMALL, CR_NO_SUCH_VALUE,
    CR_SUCCESS, DN_HAS_PROBLEM,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_FirstInstallDate, DEVPKEY_Device_HardwareIds,
    DEVPKEY_Device_Service, DEVPROP_TYPE_FILETIME, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
    DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows_core::{GUID, PCWSTR};

use crate::wasapi::driver::DriverDevnode;
use crate::wasapi::endpoints::Parent;

/// The device instance id of endpoint `endpoint_id`'s software device.
fn endpoint_instance(endpoint_id: &str) -> String {
    format!(r"SWD\MMDEVAPI\{endpoint_id}")
}

/// `text` as a NUL-terminated wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The devnode of instance id `instance`, when it is present.
#[allow(unsafe_code)]
fn locate(instance: &str) -> Option<u32> {
    let id = wide(instance);
    let mut devinst = 0_u32;
    // SAFETY: `id` is a NUL-terminated wide string that outlives the call; `devinst` is a local.
    let result = unsafe {
        CM_Locate_DevNodeW(
            &raw mut devinst,
            PCWSTR(id.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    (result == CR_SUCCESS).then_some(devinst)
}

/// The instance id of devnode `devinst`.
#[allow(unsafe_code)]
fn instance_id(devinst: u32) -> Option<String> {
    // MAX_DEVICE_ID_LEN is 200, the terminator besides.
    let mut buffer = [0_u16; 201];
    // SAFETY: `buffer` is a local the call writes at most its length into.
    let result = unsafe { CM_Get_Device_IDW(devinst, &mut buffer, 0) };
    (result == CR_SUCCESS).then(|| strings(&buffer).into_iter().next().unwrap_or_default())
}

/// How a property could not be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unread {
    /// The devnode has no such property.
    Absent,
    /// The caller may not read it: a standard user, for a custom property Users cannot read.
    Denied,
    /// Any other failure.
    Failed,
}

/// Property `key` of devnode `devinst`: its type and its bytes.
#[allow(unsafe_code)]
fn property(devinst: u32, key: &DEVPROPKEY) -> Result<(DEVPROPTYPE, Vec<u8>), Unread> {
    let refused = |result: CONFIGRET| match result {
        CR_NO_SUCH_VALUE => Unread::Absent,
        CR_ACCESS_DENIED => Unread::Denied,
        _ => Unread::Failed,
    };
    let mut kind = DEVPROPTYPE(0);
    let mut size = 0_u32;
    // SAFETY: a size query: no buffer, `kind` and `size` are locals, `key` outlives the call.
    let result =
        unsafe { CM_Get_DevNode_PropertyW(devinst, key, &raw mut kind, None, &raw mut size, 0) };
    if result == CR_SUCCESS {
        return Ok((kind, Vec::new()));
    }
    if result != CR_BUFFER_SMALL {
        return Err(refused(result));
    }
    let mut buffer = vec![0_u8; size as usize];
    // SAFETY: `buffer` holds `size` bytes, the size the call asked for; the rest as above.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &raw mut kind,
            Some(buffer.as_mut_ptr()),
            &raw mut size,
            0,
        )
    };
    if result != CR_SUCCESS {
        return Err(refused(result));
    }
    buffer.truncate(size as usize);
    Ok((kind, buffer))
}

/// The UTF-16 words of `bytes`, little-endian; an odd last byte is dropped.
fn words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

/// The strings of a NUL-separated wide buffer, up to the first empty one: one for a
/// `DEVPROP_TYPE_STRING`, every entry of a `DEVPROP_TYPE_STRING_LIST` (a REG_MULTI_SZ).
pub(crate) fn strings(words: &[u16]) -> Vec<String> {
    words
        .split(|&word| word == 0)
        .take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// A `DEVPROP_TYPE_STRING` property's text; `None` for any other type or an empty one.
pub(crate) fn string(kind: DEVPROPTYPE, bytes: &[u8]) -> Option<String> {
    (kind == DEVPROP_TYPE_STRING)
        .then(|| strings(&words(bytes)).into_iter().next())
        .flatten()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// A `DEVPROP_TYPE_STRING_LIST` property's entries; empty for any other type.
pub(crate) fn string_list(kind: DEVPROPTYPE, bytes: &[u8]) -> Vec<String> {
    if kind == DEVPROP_TYPE_STRING_LIST {
        strings(&words(bytes))
    } else {
        Vec::new()
    }
}

/// A `DEVPROP_TYPE_FILETIME` property's 100 ns ticks; `None` for any other type or size.
pub(crate) fn filetime(kind: DEVPROPTYPE, bytes: &[u8]) -> Option<u64> {
    let bytes: [u8; 8] = bytes.try_into().ok()?;
    (kind == DEVPROP_TYPE_FILETIME).then(|| u64::from_le_bytes(bytes))
}

/// A `DEVPROP_TYPE_UINT32` property's value; `None` for any other type or size.
pub(crate) fn uint32(kind: DEVPROPTYPE, bytes: &[u8]) -> Option<u32> {
    let bytes: [u8; 4] = bytes.try_into().ok()?;
    (kind == DEVPROP_TYPE_UINT32).then(|| u32::from_le_bytes(bytes))
}

/// The classifier's facts of devnode `devinst`: its service and ids, with its instance id.
fn parent_facts(devinst: u32) -> Option<Parent> {
    let instance_id = instance_id(devinst)?;
    let service = property(devinst, &DEVPKEY_Device_Service)
        .ok()
        .and_then(|(kind, bytes)| string(kind, &bytes));
    let list = |key: &DEVPROPKEY| {
        property(devinst, key)
            .map(|(kind, bytes)| string_list(kind, &bytes))
            .unwrap_or_default()
    };
    Some(Parent {
        instance_id,
        service,
        hardware_ids: list(&DEVPKEY_Device_HardwareIds),
        compatible_ids: list(&DEVPKEY_Device_CompatibleIds),
        working: devnode_working(devinst),
    })
}

/// Whether devnode `devinst` is started without a problem (`CM_Get_DevNode_Status`: problem 0).
#[allow(unsafe_code)]
fn devnode_working(devinst: u32) -> bool {
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    // SAFETY: both locals; `devinst` a located devnode.
    let result = unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, devinst, 0) };
    result == CR_SUCCESS && problem.0 == 0
}

/// The parent devnode of endpoint `endpoint_id`, read: `None` when the configuration manager will
/// not give it — then the endpoint's names alone decide whether it is FxSound's, as in 1.0.
#[allow(unsafe_code)]
pub(crate) fn parent_of(endpoint_id: &str) -> Option<Parent> {
    let endpoint = locate(&endpoint_instance(endpoint_id))?;
    let mut parent = 0_u32;
    // SAFETY: `parent` is a local; `endpoint` a devnode just located.
    let result = unsafe { CM_Get_Parent(&raw mut parent, endpoint, 0) };
    if result != CR_SUCCESS {
        return None;
    }
    parent_facts(parent)
}

/// The tag's property `pid` in CrossFX's category.
fn tag_key(pid: u32) -> DEVPROPKEY {
    let category = fxvad::TAG_CATEGORY;
    DEVPROPKEY {
        fmtid: GUID::from_values(
            category.data1,
            category.data2,
            category.data3,
            category.data4,
        ),
        pid,
    }
}

/// CrossFX's tag on devnode `devinst` (the driver design §3.3): read, absent, or unreadable for
/// this user.
fn tag(devinst: u32) -> TagRead {
    let read = |pid: u32| property(devinst, &tag_key(pid));
    let record_id = read(fxvad::tag_pid::RECORD_ID);
    let created = read(fxvad::tag_pid::CREATED_BY_CROSSFX);
    let first = read(fxvad::tag_pid::FIRST_INSTALL_DATE);
    let all = [&record_id, &created, &first];
    if all.iter().any(|read| matches!(read, Err(Unread::Denied))) {
        return TagRead::Unreadable;
    }
    if all.iter().all(|read| read.is_err()) {
        return TagRead::Absent;
    }
    TagRead::Read(Tag {
        record_id: record_id
            .ok()
            .and_then(|(kind, bytes)| string(kind, &bytes)),
        created_by_crossfx: created.ok().and_then(|(kind, bytes)| uint32(kind, &bytes)) == Some(1),
        first_install_date: first.ok().and_then(|(kind, bytes)| filetime(kind, &bytes)),
    })
}

/// Devnode `devinst`'s problem code, when it has one.
#[allow(unsafe_code)]
fn problem(devinst: u32) -> Option<u32> {
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    // SAFETY: both are locals; `devinst` a located devnode.
    let result = unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, devinst, 0) };
    (result == CR_SUCCESS && status.0 & DN_HAS_PROBLEM.0 != 0).then_some(problem.0)
}

/// The instance ids of every present devnode the system enumerates (`ROOT`): where every
/// software-only driver's devnode is, FxSound's and DFX's among them.
#[allow(unsafe_code)]
fn root_devnodes() -> Vec<String> {
    let filter = wide("ROOT");
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut size = 0_u32;
    // SAFETY: `size` is a local; `filter` a NUL-terminated wide string that outlives the call.
    let result =
        unsafe { CM_Get_Device_ID_List_SizeW(&raw mut size, PCWSTR(filter.as_ptr()), flags) };
    if result != CR_SUCCESS || size == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0_u16; size as usize];
    // SAFETY: `buffer` holds the size the call asked for; `filter` as above.
    let result = unsafe { CM_Get_Device_ID_ListW(PCWSTR(filter.as_ptr()), &mut buffer, flags) };
    if result != CR_SUCCESS {
        return Vec::new();
    }
    strings(&buffer)
}

/// Every present devnode of FxSound LLC's drivers: those the system enumerates, and the parents of
/// `more` (instance ids, the FxSound endpoints' parents found elsewhere), each classified by its
/// bound service, else its ids — never by names, which a devnode does not carry. Its endpoints'
/// states are the caller's to add ([`DriverDevnode::disabled_endpoint`]).
pub(crate) fn driver_devnodes(more: &[String]) -> Vec<DriverDevnode> {
    let mut ids = root_devnodes();
    for id in more {
        if !ids.iter().any(|known| known.eq_ignore_ascii_case(id)) {
            ids.push(id.clone());
        }
    }
    ids.iter()
        .filter_map(|id| {
            let devinst = locate(id)?;
            let facts = parent_facts(devinst)?;
            let kind = fxvad::classify(&DeviceFacts {
                service: facts.service.as_deref(),
                hardware_ids: &facts.hardware_ids,
                compatible_ids: &facts.compatible_ids,
                ..DeviceFacts::default()
            })?
            .kind;
            let first_install_date = property(devinst, &DEVPKEY_Device_FirstInstallDate)
                .ok()
                .and_then(|(kind, bytes)| filetime(kind, &bytes));
            Some(DriverDevnode {
                devnode: fxvad::Devnode {
                    instance_id: facts.instance_id,
                    hardware_ids: facts.hardware_ids,
                    first_install_date,
                    tag: tag(devinst),
                },
                kind,
                problem: problem(devinst),
                disabled_endpoint: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as the little-endian bytes of a NUL-terminated wide string.
    fn bytes_of(parts: &[&str]) -> Vec<u8> {
        let mut words: Vec<u16> = Vec::new();
        for part in parts {
            words.extend(part.encode_utf16());
            words.push(0);
        }
        words.push(0);
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// T-I2's fixtures: an FxSound parent's properties as `CM_Get_DevNode_PropertyW` returns them
    /// — the service, the hardware and compatible ids as a multi-string — decode to the facts the
    /// classifier takes, and classify as the FxSound driver by its service.
    #[test]
    fn an_fxsound_parent_s_properties_decode_and_classify_by_the_service() {
        let service = bytes_of(&["FXVAD"]);
        let hardware = bytes_of(&[r"Root\FXVAD"]);
        let compatible = bytes_of(&[]);
        assert_eq!(
            string(DEVPROP_TYPE_STRING, &service).as_deref(),
            Some("FXVAD")
        );
        let hardware_ids = string_list(DEVPROP_TYPE_STRING_LIST, &hardware);
        assert_eq!(hardware_ids, [r"Root\FXVAD"]);
        let compatible_ids = string_list(DEVPROP_TYPE_STRING_LIST, &compatible);
        assert!(compatible_ids.is_empty());
        let classified = fxvad::classify(&DeviceFacts {
            service: Some("FXVAD"),
            hardware_ids: &hardware_ids,
            compatible_ids: &compatible_ids,
            ..DeviceFacts::default()
        })
        .expect("FxSound's");
        assert_eq!(classified.kind, fxvad::DriverKind::Fxvad);
        assert_eq!(classified.basis, fxvad::Basis::Service);
        // A DFX parent with no service bound: by its compatible id.
        let ids = string_list(
            DEVPROP_TYPE_STRING_LIST,
            &bytes_of(&[r"ROOT\MEDIA", "*DFX12"]),
        );
        assert_eq!(ids, [r"ROOT\MEDIA", "*DFX12"]);
        let classified = fxvad::classify(&DeviceFacts {
            compatible_ids: &ids,
            ..DeviceFacts::default()
        })
        .expect("DFX's");
        assert_eq!(classified.kind, fxvad::DriverKind::Dfx);
        assert_eq!(classified.basis, fxvad::Basis::DeviceId);
        // A Realtek parent: another service, no FxSound driver.
        assert_eq!(
            fxvad::classify(&DeviceFacts {
                service: string(DEVPROP_TYPE_STRING, &bytes_of(&["IntcAzAudAddService"]))
                    .as_deref(),
                friendly_name: "FxSound Speakers (FxSound Audio Enhancer)",
                ..DeviceFacts::default()
            }),
            None
        );
    }

    #[test]
    fn property_buffers_of_the_wrong_type_or_size_read_as_nothing() {
        let text = bytes_of(&["FXVAD"]);
        assert_eq!(string(DEVPROP_TYPE_STRING_LIST, &text), None);
        assert_eq!(string(DEVPROP_TYPE_STRING, &bytes_of(&[""])), None);
        assert_eq!(string(DEVPROP_TYPE_STRING, &bytes_of(&["  "])), None);
        assert!(string_list(DEVPROP_TYPE_STRING, &text).is_empty());
        let ticks = 133_000_000_000_000_001_u64;
        assert_eq!(
            filetime(DEVPROP_TYPE_FILETIME, &ticks.to_le_bytes()),
            Some(ticks)
        );
        assert_eq!(filetime(DEVPROP_TYPE_UINT32, &ticks.to_le_bytes()), None);
        assert_eq!(filetime(DEVPROP_TYPE_FILETIME, &[0; 4]), None);
        assert_eq!(uint32(DEVPROP_TYPE_UINT32, &1_u32.to_le_bytes()), Some(1));
        assert_eq!(uint32(DEVPROP_TYPE_UINT32, &[1, 0]), None);
        assert_eq!(uint32(DEVPROP_TYPE_STRING, &1_u32.to_le_bytes()), None);
        // An odd byte at the end, a missing terminator: what is whole is read.
        let mut odd = bytes_of(&["Root"]);
        odd.truncate(odd.len() - 3);
        assert_eq!(strings(&words(&odd)), ["Root"]);
    }

    #[test]
    fn an_endpoint_s_software_device_is_named_after_it() {
        assert_eq!(
            endpoint_instance("{0.0.0.00000000}.{73ca9fe5}"),
            r"SWD\MMDEVAPI\{0.0.0.00000000}.{73ca9fe5}"
        );
        let key = tag_key(fxvad::tag_pid::RECORD_ID);
        assert_eq!(key.pid, 2);
        assert_eq!(
            format!("{:?}", key.fmtid).to_ascii_lowercase(),
            "80ee8085-ea11-4706-85cc-23d4fcf00597"
        );
    }
}
