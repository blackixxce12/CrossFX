//! What the elevated helper and the app both have to decide the same way about a microphone (or
//! an output) that already carries somebody else's settings: the maker's own audio effects, the
//! Windows switches CrossFX may change on the user's word, a microphone that was plugged into
//! another port and one that is only unplugged for a moment. Pure functions, no Windows types.
//!
//! # «Beside» and «instead»
//! A capture endpoint names the audio effects of its maker in lists of class ids under
//! `FxProperties`: single values (`{d04e05a6-…},5` stream, `,6` mode, `,7` endpoint effect; the
//! older `,1`/`,2`) and composite lists (`,13`, `,14`, `,15` for the same three places).
//! CrossFX's microphone effect lives in the mode place, `,14`.
//!
//! What Microsoft documents: the composite key is "identical to `PKEY_FX_ModeEffectClsid` … but it
//! is a composite …, to allow multiple effects in a single position", Windows 10 1803 and later
//! (<https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/pkey-compositefx-modeeffectclsid>),
//! and, of a mode effect "implemented as a series of chained APOs, only the APO closest to the
//! device may implement" `IApoAcousticEchoCancellation`
//! (<https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/windows-11-apis-for-audio-processing-objects>).
//! What it does **not** document: whether a composite list hides the single value of its own place
//! or of every place, and in which order a list is called. Observed by others: "Composite entries
//! take priority over Single ones" (Equalizer APO, ticket 103,
//! <https://sourceforge.net/p/equalizerapo/tickets/103/>); with any of the newer values present
//! the `,1`/`,2` ones are ignored (<https://github.com/dechamps/APO>); the entries run in the
//! order they are listed. So:
//!
//! * the maker's mode effect is carried into our composite list, because next to that list its
//!   single value would no longer run;
//! * the maker's single stream and endpoint effects are copied into *their* composite lists too:
//!   if a composite hides only its own place the copy changes nothing, and if it hides all of
//!   them the copy is what keeps those effects running. The single values stay where they are;
//! * CrossFX's effect is the **first** entry: sound goes from the device to the program, so the
//!   first one is the closest to the device — which the echo canceller has to be.

use crate::apo::{CAPTURE_CLSID_LIST_PIDS, CLSID_CAPTURE_APO, MODE_DEFAULT};

/// The value in an endpoint's `Properties` behind the check box "Allow applications to take
/// exclusive control of this device" of Windows' sound settings. A DWORD; absent means allowed.
/// Microsoft gives it no public name.
pub const PKEY_EXCLUSIVE_ALLOWED: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},3";
/// `PKEY_Device_ContainerId` in an endpoint's `Properties`.
pub const PKEY_CONTAINER_ID: &str = "{8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c},2";
/// The container every built-in and virtual device shares: it says "this computer", not which
/// device, so it never tells two microphones apart.
pub const SYSTEM_CONTAINER: &str = "{00000000-0000-0000-FFFF-FFFFFFFFFFFF}";
/// How many absent microphones the app asks the helper to keep registered at most.
pub const KEEP_MAX: usize = 8;

/// How CrossFX's microphone effect joins the maker's own effects, chosen by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VendorMode {
    /// Both run: the list holds CrossFX's effect and the maker's.
    Beside,
    /// The mode-effect list holds CrossFX's effect alone; the maker's value waits in the
    /// helper's record and goes back when CrossFX's effect is removed. If another program has put
    /// itself into the list meanwhile, the list is that program's: it then only loses CrossFX's
    /// effect, and the maker's value does not come back over it.
    Instead,
}

impl VendorMode {
    /// The stable key (the helper's switch, `--status`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Beside => "beside",
            Self::Instead => "instead",
        }
    }

    /// The mode of a [`key`](Self::key).
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "beside" => Some(Self::Beside),
            "instead" => Some(Self::Instead),
            _ => None,
        }
    }
}

/// What a microphone's effect lists say about its maker's effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VendorEffects {
    /// Some list names an effect that is not CrossFX's.
    pub present: bool,
    /// CrossFX's effect can run together with them.
    pub beside: bool,
    /// CrossFX's effect can take the place of the maker's mode effect.
    pub instead: bool,
}

impl VendorEffects {
    /// Whether `mode` can be offered.
    #[must_use]
    pub const fn allows(self, mode: VendorMode) -> bool {
        match mode {
            VendorMode::Beside => self.beside,
            VendorMode::Instead => self.instead,
        }
    }
}

/// Judge the capture effect lists of one microphone. `list(pid)` gives the (trimmed, well-formed)
/// class ids of `{d04e05a6-…},pid`, empty when absent; `modes` the mode-effect mode list, `None`
/// when absent; `loadable(clsid)` whether Windows can create that class. The caller refuses
/// malformed lists itself before asking.
///
/// «Beside» is refused, leaving «instead», when
/// * the maker has only the oldest effects (`,1`/`,2`): they are initialised differently, so
///   carried into a composite list they would fail to load, and after ten failures Windows turns
///   off every effect of the microphone;
/// * the maker's mode effect has no mode list, or one without the default mode: which modes it
///   can take is then unknown, and adding one would run it where its maker did not want it;
/// * a class to be copied is not registered on this computer.
///
/// Both are refused when CrossFX's own class is in a list it never writes.
#[must_use]
pub fn capture_vendor_effects(
    list: &dyn Fn(u32) -> Vec<String>,
    modes: Option<&[String]>,
    loadable: &mut dyn FnMut(&str) -> bool,
) -> VendorEffects {
    let ours = |clsid: &String| clsid.eq_ignore_ascii_case(CLSID_CAPTURE_APO);
    let foreign =
        |pid: u32| -> Vec<String> { list(pid).into_iter().filter(|clsid| !ours(clsid)).collect() };
    let misplaced = CAPTURE_CLSID_LIST_PIDS
        .iter()
        .any(|&pid| pid != 14 && list(pid).iter().any(ours));
    let present = CAPTURE_CLSID_LIST_PIDS
        .iter()
        .any(|&pid| !foreign(pid).is_empty());
    if misplaced || !present {
        return VendorEffects {
            present,
            beside: false,
            instead: false,
        };
    }
    let oldest_only = [1, 2].iter().any(|&pid| !foreign(pid).is_empty())
        && [5, 6, 7, 13, 14, 15]
            .iter()
            .all(|&pid| foreign(pid).is_empty());
    let carried = carried_effects(&foreign);
    let modes_ok = match modes {
        Some(modes) => modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case(MODE_DEFAULT)),
        None => carried.mode.is_empty(),
    };
    let copied_ok = [&carried.stream, &carried.mode, &carried.endpoint]
        .into_iter()
        .flatten()
        .all(|clsid| loadable(clsid));
    VendorEffects {
        present,
        beside: !oldest_only && modes_ok && copied_ok,
        instead: true,
    }
}

/// The maker's effects that «beside» puts into the three composite lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CarriedEffects {
    /// For `,13`.
    pub stream: Vec<String>,
    /// For `,14`, behind CrossFX's own.
    pub mode: Vec<String>,
    /// For `,15`.
    pub endpoint: Vec<String>,
}

/// The maker's effects of each place: its composite list, or its single value when it has none.
#[must_use]
pub fn carried_effects(foreign: &dyn Fn(u32) -> Vec<String>) -> CarriedEffects {
    let of = |composite: u32, single: u32| {
        let list = foreign(composite);
        if list.is_empty() {
            foreign(single)
        } else {
            list
        }
    };
    CarriedEffects {
        stream: of(13, 5),
        mode: of(14, 6),
        endpoint: of(15, 7),
    }
}

/// The container id of an endpoint from its registry bytes (a serialised `VT_CLSID`: an 8-byte
/// header, then the GUID), as a braced upper-case GUID. `None` for anything else.
#[must_use]
pub fn container_id(bytes: &[u8]) -> Option<String> {
    let guid = match bytes.len() {
        24 if bytes[0] == 0x48 && bytes[1..4] == [0, 0, 0] => &bytes[8..24],
        _ => return None,
    };
    let mut text = format!(
        "{{{:08X}-{:04X}-{:04X}-",
        u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]]),
        u16::from_le_bytes([guid[4], guid[5]]),
        u16::from_le_bytes([guid[6], guid[7]]),
    );
    for (index, byte) in guid[8..].iter().enumerate() {
        if index == 2 {
            text.push('-');
        }
        text.push_str(&format!("{byte:02X}"));
    }
    text.push('}');
    Some(text)
}

/// Whether a container id names one device rather than the computer itself or nothing.
#[must_use]
pub fn container_identifies_device(container: &str) -> bool {
    !container.eq_ignore_ascii_case(SYSTEM_CONTAINER)
        && container
            .bytes()
            .any(|byte| byte.is_ascii_hexdigit() && byte != b'0')
}

/// One microphone as the search for a device's former port sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortFacts<'a> {
    /// The endpoint (compared without case).
    pub endpoint: &'a str,
    /// Its container id.
    pub container: Option<&'a str>,
    /// CrossFX's effect is registered on it.
    pub registered: bool,
    /// Windows has the device connected now.
    pub present: bool,
}

/// The registered endpoint that is the same device as `endpoint` in the port it was plugged into
/// before: the same container id, registered, and not connected now. `None` unless there is
/// exactly one — two would mean the id does not tell the devices apart, and then CrossFX does not
/// guess. The name is never looked at.
///
/// Windows makes the container id from the device's serial number. A device without one gets a new
/// id in every port and is simply not recognised here.
#[must_use]
pub fn former_port<'a>(endpoint: &str, all: &[PortFacts<'a>]) -> Option<&'a str> {
    let current = all
        .iter()
        .find(|facts| facts.endpoint.eq_ignore_ascii_case(endpoint))?;
    if current.registered || !current.present {
        return None;
    }
    let container = current
        .container
        .filter(|id| container_identifies_device(id))?;
    let mut same = all.iter().filter(|facts| {
        !facts.endpoint.eq_ignore_ascii_case(endpoint)
            && facts
                .container
                .is_some_and(|id| id.eq_ignore_ascii_case(container))
    });
    let only = same.next()?;
    (same.next().is_none() && only.registered && !only.present).then_some(only.endpoint)
}

/// The microphones that stay registered although another one is due (`mic_apo_keep`).
///
/// When the default microphone is unplugged, Windows makes the next one the default at once.
/// CrossFX then processes that one, but the first was not given up by anybody: taking its
/// registration away would ask for the administrator's consent again when it is plugged back in.
/// A registered microphone that is not the selected one costs nothing: without the engine's lease
/// the effect passes the sound through.
///
/// `due` is the new due microphone (empty: none), `previous_due` the one it replaces.
/// `chosen_by_user`: the microphone was picked in CrossFX, so the old one was given up.
/// `present`: whether Windows has an endpoint connected now.
#[must_use]
pub fn next_keep(
    previous_keep: &[String],
    previous_due: Option<&str>,
    due: &str,
    chosen_by_user: bool,
    present: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    if due.trim().is_empty() || chosen_by_user {
        return Vec::new();
    }
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let returning = previous_keep.iter().any(|kept| same(kept, due));
    let mut keep: Vec<String> = Vec::new();
    if let Some(old) = previous_due.map(str::trim)
        && !old.is_empty()
        && !same(old, due)
        // Unplugged; or the due one has just come back and the other was only standing in for it.
        && (!present(old) || returning)
    {
        keep.push(old.to_owned());
    }
    for kept in previous_keep {
        if !same(kept, due) && !keep.iter().any(|known| same(known, kept)) {
            keep.push(kept.clone());
        }
    }
    keep.truncate(KEEP_MAX);
    keep
}

/// The text of a `mic_apo_keep` value.
#[must_use]
pub fn keep_text(keep: &[String]) -> String {
    keep.join(";")
}

/// The endpoints a `mic_apo_keep` value names, as bare endpoint GUIDs. Anything that is not one is
/// left out: this list only ever *spares* a registration, so nothing is lost by ignoring an entry.
#[must_use]
pub fn parse_keep(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(';') {
        if let Some(guid) = crate::apo::canonical_endpoint_guid(part)
            && !out.iter().any(|known| known.eq_ignore_ascii_case(&guid))
        {
            out.push(guid);
        }
        if out.len() == KEEP_MAX {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const V1: &str = "{A060C797-0000-4000-8000-000000000001}";
    const V2: &str = "{A060D0CB-0000-4000-8000-000000000002}";
    const A: &str = "{11111111-1111-4111-8111-111111111111}";
    const B: &str = "{22222222-2222-4222-8222-222222222222}";
    const C: &str = "{33333333-3333-4333-8333-333333333333}";

    fn judge(lists: &[(u32, &[&str])], modes: Option<&[&str]>, loadable: bool) -> VendorEffects {
        let map: BTreeMap<u32, Vec<String>> = lists
            .iter()
            .map(|(pid, ids)| (*pid, ids.iter().map(|id| (*id).to_owned()).collect()))
            .collect();
        let modes: Option<Vec<String>> =
            modes.map(|modes| modes.iter().map(|mode| (*mode).to_owned()).collect());
        capture_vendor_effects(
            &|pid| map.get(&pid).cloned().unwrap_or_default(),
            modes.as_deref(),
            &mut |_| loadable,
        )
    }

    #[test]
    fn the_makers_effects_are_judged_by_what_can_be_carried() {
        let default: Option<&[&str]> = Some(&[MODE_DEFAULT]);
        assert_eq!(judge(&[], None, true), VendorEffects::default());
        assert_eq!(
            judge(&[(14, &[CLSID_CAPTURE_APO])], default, true),
            VendorEffects::default()
        );
        let both = VendorEffects {
            present: true,
            beside: true,
            instead: true,
        };
        let instead = VendorEffects {
            beside: false,
            ..both
        };
        assert_eq!(judge(&[(14, &[V1, V2])], default, true), both);
        assert_eq!(judge(&[(6, &[V1])], default, true), both);
        // Ours already among them (a repeated run).
        assert_eq!(
            judge(&[(14, &[CLSID_CAPTURE_APO, V1])], default, true),
            both
        );
        // Only a stream or endpoint effect: no mode list is needed for a mode effect it lacks.
        assert_eq!(judge(&[(15, &[V1])], None, true), both);
        // The mode effect's modes are unknown, or do not include the default one.
        assert_eq!(judge(&[(14, &[V1])], None, true), instead);
        assert_eq!(
            judge(&[(14, &[V1])], Some(&[crate::apo::MODE_RAW]), true),
            instead
        );
        // The oldest effects cannot be chained; next to a newer one they do not run anyway.
        assert_eq!(judge(&[(1, &[V1])], default, true), instead);
        assert_eq!(judge(&[(1, &[V1]), (6, &[V2])], default, true), both);
        assert_eq!(judge(&[(6, &[V1])], default, false), instead);
        // Ours where CrossFX never writes it: nothing is offered.
        assert_eq!(
            judge(&[(6, &[CLSID_CAPTURE_APO]), (15, &[V1])], default, true),
            VendorEffects {
                present: true,
                beside: false,
                instead: false
            }
        );
    }

    #[test]
    fn the_carried_effects_prefer_the_composite_lists() {
        let map: BTreeMap<u32, Vec<String>> = [
            (5, vec![V1.to_owned()]),
            (6, vec![V1.to_owned()]),
            (14, vec![V2.to_owned()]),
        ]
        .into();
        assert_eq!(
            carried_effects(&|pid| map.get(&pid).cloned().unwrap_or_default()),
            CarriedEffects {
                stream: vec![V1.to_owned()],
                mode: vec![V2.to_owned()],
                endpoint: Vec::new(),
            }
        );
    }

    #[test]
    fn container_ids_are_read_from_the_serialised_guid() {
        let mut bytes = vec![0x48, 0, 0, 0, 1, 0, 0, 0];
        bytes.extend([
            0x57, 0x9C, 0x00, 0x54, 0x34, 0x12, 0x78, 0x56, 0x80, 0x01, 1, 2, 3, 4, 5, 6,
        ]);
        assert_eq!(
            container_id(&bytes).as_deref(),
            Some("{54009C57-1234-5678-8001-010203040506}")
        );
        assert_eq!(container_id(&bytes[..23]), None);
        bytes[0] = 0x41;
        assert_eq!(container_id(&bytes), None);
        assert!(!container_identifies_device(SYSTEM_CONTAINER));
        assert!(!container_identifies_device(
            "{00000000-0000-0000-0000-000000000000}"
        ));
        assert!(container_identifies_device(A));
    }

    #[test]
    fn a_former_port_is_named_only_when_there_is_exactly_one() {
        let facts = |endpoint, container, registered, present| PortFacts {
            endpoint,
            container,
            registered,
            present,
        };
        let new = facts(A, Some(C), false, true);
        let old = facts(B, Some(C), true, false);
        assert_eq!(former_port(A, &[new, old]), Some(B));
        // Still connected (a second identical device), not registered, or another container.
        assert_eq!(former_port(A, &[new, facts(B, Some(C), true, true)]), None);
        assert_eq!(
            former_port(A, &[new, facts(B, Some(C), false, false)]),
            None
        );
        assert_eq!(
            former_port(A, &[new, facts(B, Some(V1), true, false)]),
            None
        );
        assert_eq!(former_port(A, &[new, facts(B, None, true, false)]), None);
        // Two of them: ambiguous.
        assert_eq!(
            former_port(A, &[new, old, facts(V2, Some(C), true, false)]),
            None
        );
        assert_eq!(
            former_port(A, &[new, old, facts(V2, Some(C), false, true)]),
            None
        );
        // The computer's own container says nothing.
        let shared = Some(SYSTEM_CONTAINER);
        assert_eq!(
            former_port(
                A,
                &[facts(A, shared, false, true), facts(B, shared, true, false)]
            ),
            None
        );
        // Already set up here, or itself not connected.
        assert_eq!(former_port(A, &[facts(A, Some(C), true, true), old]), None);
        assert_eq!(
            former_port(A, &[facts(A, Some(C), false, false), old]),
            None
        );
    }

    #[test]
    fn an_unplugged_microphone_keeps_its_registration_until_it_is_given_up() {
        let none: [String; 0] = [];
        // A is unplugged, Windows moves to B.
        let keep = next_keep(&none, Some(A), B, false, &|id| id != A);
        assert_eq!(keep, [A]);
        // B is unplugged as well.
        assert_eq!(next_keep(&keep, Some(B), C, false, &|id| id == C), [B, A]);
        // A comes back: B only stood in for it and stays registered.
        assert_eq!(next_keep(&keep, Some(B), A, false, &|_| true), [B]);
        // The user changed the Windows default with both connected: A was given up.
        assert!(next_keep(&none, Some(A), B, false, &|_| true).is_empty());
        // Chosen in CrossFX, or the mode is off.
        assert!(next_keep(&keep, Some(B), C, true, &|_| false).is_empty());
        assert!(next_keep(&keep, Some(B), "", false, &|_| false).is_empty());
        // Nothing changed: the list stays.
        assert_eq!(next_keep(&keep, Some(B), B, false, &|_| true), keep);
        // Bounded.
        let many: Vec<String> = (0..20).map(|n| format!("id{n}")).collect();
        assert_eq!(
            next_keep(&many, Some(A), B, false, &|_| false).len(),
            KEEP_MAX
        );
    }

    #[test]
    fn the_keep_value_round_trips_and_ignores_what_is_not_an_endpoint() {
        let keep = vec![A.to_owned(), format!("{{0.0.1.00000000}}.{B}")];
        assert_eq!(parse_keep(&keep_text(&keep)), [A, B]);
        assert_eq!(parse_keep(&format!("x;;{A};{A};../{B}x")), [A]);
        assert!(parse_keep("").is_empty());
    }
}
