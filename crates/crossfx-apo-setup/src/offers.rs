//! What `plan`/`status` say about the things a user can agree to beyond the ordinary
//! registration: the maker's effects, RAW, the enhancements switch, exclusive control and a
//! microphone's former port. The app draws its buttons from this.
//!
//! Every "available" here is the answer of the very planner `repair` runs ([`judge_due`]), asked
//! with the switches the button would pass, so a button never offers what the helper then
//! refuses. Read-only, and without the journal: only administrators may read that. It could change
//! which list a removal puts back, and whose the mode list is; where the latter decides, nothing
//! is offered ([`modes_may_be_ours`]).

use crossfx_core::apo::{CLSID_CAPTURE_APO, MicApo, capture_mode_list};
use crossfx_core::apo_vendor::{VendorMode, former_port};
use serde::Serialize;

use crate::capture::{
    CaptureVerdict, capture_endpoint_listed, evaluate_capture, judge_due, port_facts,
};
use crate::decide::{Verdict, evaluate_endpoint, is_hardware_output, normalized_list};
use crate::os::{CaptureEndpointSnapshot, EndpointSnapshot, FxValue, HostFacts, Os};
use crate::settings::{self, Entry, Flow, Record, Request, SettingKey};

/// The reason code of a microphone whose choices are on a record this helper cannot use.
pub const SETTINGS_UNREADABLE: &str = "settings_unreadable";

/// The maker's own effects of a microphone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VendorOffer {
    /// The microphone has some, also while CrossFX's runs instead of them.
    pub present: bool,
    /// `beside` or `instead` while CrossFX's effect is set up that way.
    pub mode: Option<&'static str>,
    /// `--microphone-effects=beside` would work (with `--microphone-raw=off` while RAW is on).
    pub beside: bool,
    /// `--microphone-effects=instead` would work.
    pub instead: bool,
}

/// The effect for programs that ask for the raw microphone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RawOffer {
    /// The user chose it.
    pub on: bool,
    /// `--microphone-raw=on` would work.
    pub available: bool,
    /// Why not (`raw_beside_vendor`, or the microphone's own reason).
    pub reason: Option<&'static str>,
}

/// Windows' "audio enhancements" of one endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnhancementsOffer {
    /// They are switched off, so no effect runs.
    pub off: bool,
    /// `--microphone-enhancements=on` (`--output-enhancements=on`) would work.
    pub can_turn_on: bool,
    /// CrossFX switched them on; a removal puts the switch back.
    pub changed_by_crossfx: bool,
}

/// Exclusive control of one endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExclusiveOffer {
    /// Windows lets programs take it; `null`: could not be read.
    pub allowed: Option<bool>,
    /// CrossFX forbade it; a removal puts the switch back.
    pub blocked_by_crossfx: bool,
    /// `--microphone-exclusive=block` (`--output-exclusive=block`) would work.
    pub available: bool,
}

/// The endpoint a microphone had in the port it was plugged into before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviousPort {
    /// Its endpoint GUID.
    pub guid: String,
    /// Its name, for showing only.
    pub name: String,
}

/// What can be agreed to about one microphone. An "available" takes for granted that the run also
/// passes what the microphone needs in any case: `--microphone-enhancements=on` while they are
/// off, and `--microphone-effects=…` while the maker's effects are there and nothing is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MicrophoneOffers {
    /// Windows has the microphone connected now.
    pub connected: bool,
    /// The maker's effects.
    pub vendor_effects: VendorOffer,
    /// RAW.
    pub raw: RawOffer,
    /// The enhancements switch.
    pub enhancements: EnhancementsOffer,
    /// Exclusive control.
    pub exclusive: ExclusiveOffer,
    /// This is a microphone CrossFX already knows from another port, and
    /// `--microphone-previous-port` would set it up here the same way.
    pub previous_port: Option<PreviousPort>,
}

/// What can be agreed to about one output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputOffers {
    /// The enhancements switch.
    pub enhancements: EnhancementsOffer,
    /// Exclusive control. "Available" takes `--output-enhancements=on` for granted while off.
    pub exclusive: ExclusiveOffer,
}

/// The record as `plan` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordView {
    /// The record, when there is one this helper can use.
    pub record: Option<Record>,
    /// `absent`, `present` or `unreadable`.
    pub state: &'static str,
}

/// Read the record for `plan`: one that cannot be used is a fact to show, not a failure.
pub fn record_view<O: Os>(os: &mut O) -> RecordView {
    match settings::load(os) {
        Ok(record) if record.entries.is_empty() => RecordView {
            record: None,
            state: "absent",
        },
        Ok(record) => RecordView {
            record: Some(record),
            state: "present",
        },
        Err(_) => RecordView {
            record: None,
            state: "unreadable",
        },
    }
}

/// The verdict `repair` would reach about `ep` with `request`.
pub fn verdict<O: Os>(
    os: &mut O,
    ep: &CaptureEndpointSnapshot,
    host: &HostFacts,
    mic_apo: MicApo,
    request: &Request,
) -> CaptureVerdict {
    match judge_due(os, ep, host, mic_apo, request, None) {
        Ok((verdict, _)) => verdict,
        Err(_) => match evaluate_capture(ep, host, mic_apo) {
            CaptureVerdict::Ineligible { reason }
                if !matches!(reason, "vendor_effects" | "enhancements_off") =>
            {
                CaptureVerdict::Ineligible { reason }
            }
            _ => CaptureVerdict::Ineligible {
                reason: SETTINGS_UNREADABLE,
            },
        },
    }
}

fn exclusive_allowed<O: Os>(os: &mut O, flow: Flow, guid: &str) -> Option<bool> {
    os.read_setting(flow, guid, SettingKey::ExclusiveAllowed)
        .ok()
        .map(|value| value.and_then(|value| value.number()) != Some(0))
}

fn switched_on_by_us(entry: Option<&Entry>) -> bool {
    entry.is_some_and(|entry| {
        entry.changes.iter().any(|change| {
            matches!(
                change.key,
                SettingKey::EnhancementsOffFx | SettingKey::EnhancementsOffProperties
            )
        })
    })
}

/// Whether the mode list of a microphone registered the ordinary way (nothing on record) may be the
/// one CrossFX wrote while the maker has a mode effect. Whose it is only the journal knows, and
/// `repair` reads it there: without a mode list of the maker's own it refuses «beside», because
/// the modes the maker's effect can take are unknown then. If the maker's list happens to say the
/// same, «beside» is missing although it would work; «instead» is there either way.
fn modes_may_be_ours(ep: &CaptureEndpointSnapshot, mic_apo: MicApo) -> bool {
    let maker_has_mode_effect = [6, 14].iter().any(|pid| {
        ep.clsid_lists
            .get(pid)
            .and_then(|list| normalized_list(list).ok().flatten())
            .is_some_and(|list| {
                list.iter()
                    .any(|id| !id.eq_ignore_ascii_case(CLSID_CAPTURE_APO))
            })
    });
    capture_endpoint_listed(ep)
        && maker_has_mode_effect
        && normalized_list(&ep.capture_modes)
            .is_ok_and(|modes| modes == Some(capture_mode_list(mic_apo)))
}

/// What can be agreed to about the microphone `ep`, one of `all`.
pub fn microphone_offers<O: Os>(
    os: &mut O,
    ep: &CaptureEndpointSnapshot,
    all: &[CaptureEndpointSnapshot],
    host: &HostFacts,
    mic_apo: MicApo,
    view: &RecordView,
) -> MicrophoneOffers {
    let entry = view
        .record
        .as_ref()
        .and_then(|record| record.entry(Flow::Capture, &ep.guid));
    let choices = entry.map(|entry| entry.choices).unwrap_or_default();
    let effects = settings::vendor_effects_of(os, view.record.as_ref(), ep);
    let off = ep.disable_sysfx == FxValue::Present(1);
    let mut refusal = |request: Request| match verdict(os, ep, host, mic_apo, &request) {
        CaptureVerdict::Eligible(_) => None,
        CaptureVerdict::Ineligible { reason } => Some(reason),
    };
    let needed = Request {
        enhancements: off,
        ..Request::default()
    };
    let with = |mode: VendorMode| Request {
        vendor: Some(mode),
        ..needed
    };
    let beside = effects.beside
        && !(entry.is_none() && modes_may_be_ours(ep, mic_apo))
        && refusal(Request {
            raw: choices.raw.then_some(false),
            ..with(VendorMode::Beside)
        })
        .is_none();
    let instead = effects.instead && refusal(with(VendorMode::Instead)).is_none();
    // Whatever the user would choose about the maker's effects, "instead" is the one that allows
    // everything else.
    let settled = if effects.present && choices.vendor.is_none() {
        with(VendorMode::Instead)
    } else {
        needed
    };
    let raw_refusal = refusal(Request {
        raw: Some(true),
        ..settled
    });
    let exclusive_available = refusal(Request {
        exclusive_blocked: Some(true),
        ..settled
    })
    .is_none();
    let can_turn_on = off && refusal(settled).is_none();
    let facts: Vec<_> = all.iter().map(port_facts).collect();
    let previous_port = former_port(&ep.guid, &facts)
        .filter(|_| {
            refusal(Request {
                from_previous_port: true,
                ..needed
            })
            .is_none()
        })
        .map(|guid| PreviousPort {
            guid: guid.to_owned(),
            name: all
                .iter()
                .find(|other| other.guid == guid)
                .map(|other| other.friendly_name.clone())
                .unwrap_or_default(),
        });
    MicrophoneOffers {
        connected: ep.present,
        vendor_effects: VendorOffer {
            present: effects.present,
            mode: choices
                .vendor
                .filter(|_| effects.present)
                .map(VendorMode::key),
            beside,
            instead,
        },
        raw: RawOffer {
            on: choices.raw,
            available: raw_refusal.is_none(),
            reason: raw_refusal,
        },
        enhancements: EnhancementsOffer {
            off,
            can_turn_on,
            changed_by_crossfx: switched_on_by_us(entry),
        },
        exclusive: ExclusiveOffer {
            allowed: exclusive_allowed(os, Flow::Capture, &ep.guid),
            blocked_by_crossfx: view
                .record
                .as_ref()
                .is_some_and(|record| record.blocks_exclusive(Flow::Capture, &ep.guid)),
            available: exclusive_available,
        },
        previous_port,
    }
}

/// What can be agreed to about the output `ep`.
pub fn output_offers<O: Os>(os: &mut O, ep: &EndpointSnapshot, view: &RecordView) -> OutputOffers {
    let entry = view
        .record
        .as_ref()
        .and_then(|record| record.entry(Flow::Render, &ep.guid));
    let off = ep.disable_sysfx == FxValue::Present(1);
    let mut switched_on = ep.clone();
    if off {
        switched_on.disable_sysfx = FxValue::Present(0);
    }
    // As `repair` goes about it: a playback device of its own, the record usable, and CrossFX's
    // effect fits once the switch is set.
    let available = view.state != "unreadable"
        && is_hardware_output(ep)
        && matches!(
            evaluate_endpoint(&switched_on, &mut |clsid| os
                .machine_clsid_registered(clsid)),
            Verdict::Eligible(_)
        );
    OutputOffers {
        enhancements: EnhancementsOffer {
            off,
            can_turn_on: off && available,
            changed_by_crossfx: switched_on_by_us(entry),
        },
        exclusive: ExclusiveOffer {
            allowed: exclusive_allowed(os, Flow::Render, &ep.guid),
            blocked_by_crossfx: view
                .record
                .as_ref()
                .is_some_and(|record| record.blocks_exclusive(Flow::Render, &ep.guid)),
            available,
        },
    }
}
