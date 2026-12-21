//! FxSound LLC's driver as the engine sees it: which devnodes run it, whose each one is, and the
//! sound-mode facts that follow (the driver design §4.2, §4.3; rev 2 §4.3).
//!
//! Pure: [`Scan`] is plain data read out of the configuration manager and CrossFX's own registry
//! keys (`super::cfgmgr`, `super::install`), and [`facts`] is a function of it and of the endpoint
//! list, so the rules are tested against devnodes written out by hand.
//!
//! # Which devnode is whose
//!
//! Every FxSound or DFX devnode the scan finds — by its bound service, else its hardware or
//! compatible ids (`crossfx_core::fxvad::classify`) — is entry 3's when
//! `crossfx_core::fxvad::ownership` says CrossFX's setup created it, and entry 4's otherwise. An
//! FxSound endpoint whose devnode the scan did not find (its parent could not be read, or it is
//! known by its names alone, as CrossFX 1.0 knew every one) is entry 4's: CrossFX never calls a
//! device its own on less than its record and tag. Nothing is pinned by an endpoint's GUID: the
//! endpoints of a devnode are found by their parent at every read (AGENTS.md §6).
//!
//! # A devnode's state
//!
//! A problem code is the devnode's state (22: disabled in Device Manager; any other: a driver
//! that does not load, for any reason). Without one, it works when one of its playback endpoints is
//! active, its endpoint is disabled in Sound settings when only a disabled one is there, and it has
//! "no endpoint" (K3) when it has none at all: still arriving, waiting for the restart its install
//! asked for, or broken in another way. Only a working one counts for `auto` (the driver design
//! §4.2, OD13), but a devnode that is there is never told as absent: not "removed", not "not
//! installed" (§3.2 item 8).

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{ApoFacts, CrossfxDriverFacts, DriverState, Edition, ModeFacts};
use crossfx_core::fxvad::{self, DriverKind, Ownership};

use super::endpoints::{Endpoint, VirtualKind};

/// The problem code of a devnode disabled in Device Manager (`CM_PROB_DISABLED`).
pub(crate) const PROBLEM_DISABLED: u32 = 22;

/// One devnode of FxSound LLC's drivers, as the scan read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DriverDevnode {
    /// What `crossfx_core::fxvad::ownership` decides on: the instance id, the hardware ids, the
    /// first-install time and CrossFX's tag.
    pub(crate) devnode: fxvad::Devnode,
    /// Which driver.
    pub(crate) kind: DriverKind,
    /// Its problem code, when it has one (`DN_HAS_PROBLEM`).
    pub(crate) problem: Option<u32>,
    /// One of its playback endpoints is disabled in Sound settings (`DEVICE_STATE_DISABLED`).
    pub(crate) disabled_endpoint: bool,
}

/// What CrossFX's installers and the system say, beside the devnodes (the driver design §3.1,
/// §3.2 item 8, §4.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InstallFacts {
    /// CrossFX's record (`HKLM\SOFTWARE\CrossFX\Fxvad`), when there is one.
    pub(crate) record: Option<fxvad::Record>,
    /// How this copy was installed: the installers' `Edition`, trusted only for the installed
    /// `crossfx.exe`.
    pub(crate) edition: Edition,
    /// `FxvadBundled = 1`.
    pub(crate) bundled: bool,
    /// `FxvadOutcome`.
    pub(crate) outcome: Option<u32>,
    /// `FxvadOutcomeTime`, a UTC FILETIME.
    pub(crate) outcome_time: Option<u64>,
    /// `FxvadDeclined = 1`: the user removed the driver or declined it in the installer.
    pub(crate) declined: bool,
    /// When the running Windows booted, a UTC FILETIME.
    pub(crate) boot: Option<u64>,
    /// The original FxSound is installed: its UpgradeCode is registered per machine with Windows
    /// Installer, or the query failed — `crossfx_core::fxvad::product_query`, the helper's rule.
    pub(crate) original_installed: bool,
    /// The machine is ARM64.
    pub(crate) arm64: bool,
}

/// Everything the driver's facts are read from at one device change: the devnodes and the install.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// Every present devnode of FxSound LLC's drivers found.
    pub(crate) devnodes: Vec<DriverDevnode>,
    /// The install's facts.
    pub(crate) install: InstallFacts,
}

impl Scan {
    /// Whose `devnode` is: entry 3's when CrossFX's record and tag say so.
    fn ownership(&self, devnode: &DriverDevnode) -> Ownership {
        fxvad::ownership(
            self.install.record.as_ref().map(|record| &record.keys),
            &devnode.devnode,
        )
    }
}

/// The sound-mode facts the engine resolves on, and the playback endpoints of the devnode CrossFX
/// owns (entry 3's; every other FxSound endpoint is entry 4's).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DriverFacts {
    /// The resolver's facts: entry 3's and entry 4's, the cable's and the APO's (rev 4 R4-D42).
    pub(crate) mode: ModeFacts,
    /// The active playback endpoints on the devnode CrossFX owns while it works: what entry 3's
    /// lane may stand on.
    pub(crate) owned: Vec<String>,
    /// Every active playback endpoint on a devnode CrossFX owns, whatever that devnode's state:
    /// what entry 4's lane never stands on (§4.4, "`{FxSound}` restricted to the entry's
    /// provenance") — a CrossFX devnode with a problem code can keep its endpoint listed.
    pub(crate) ours: Vec<String>,
}

/// The active FxSound playback endpoints on the devnodes CrossFX owns, whatever their state, found
/// by their parent and CrossFX's record and tag (never by a kept id), sorted.
pub(crate) fn ours(endpoints: &[Endpoint], scan: &Scan) -> Vec<String> {
    let mut ours: Vec<String> = scan
        .devnodes
        .iter()
        .filter(|devnode| scan.ownership(devnode) == Ownership::CrossFx)
        .flat_map(|devnode| endpoints_of(endpoints, devnode))
        .map(|endpoint| endpoint.id.clone())
        .collect();
    ours.sort();
    ours.dedup();
    ours
}

/// The order a devnode's state is told in when several share an entry: a working, free one first
/// (the entry can run), then the states nearest to working.
const fn rank(state: DriverState) -> u8 {
    match state {
        DriverState::Working => 0,
        DriverState::HeldElsewhere => 1,
        DriverState::DisabledEndpoint => 2,
        DriverState::DisabledDevice => 3,
        DriverState::Problem(_) => 4,
        DriverState::NoEndpoint => 5,
    }
}

/// The best of two states (`rank`).
fn best(a: Option<DriverState>, b: Option<DriverState>) -> Option<DriverState> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if rank(b) < rank(a) { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// The active FxSound playback endpoints of `devnode` among `endpoints`: those whose parent is it.
fn endpoints_of<'a>(endpoints: &'a [Endpoint], devnode: &DriverDevnode) -> Vec<&'a Endpoint> {
    endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
        .filter(|endpoint| endpoint.virtual_kind() == Some(VirtualKind::FxSound))
        .filter(|endpoint| {
            endpoint
                .devnode()
                .is_some_and(|id| id.eq_ignore_ascii_case(devnode.devnode.instance_id.trim()))
        })
        .collect()
}

/// `devnode`'s state (module docs, "A devnode's state"); `None` when it counts as absent. `held`
/// says whether another session's CrossFX holds the lane of its instance id (the lane mutex, §4.7).
fn state(
    devnode: &DriverDevnode,
    active: bool,
    held: &impl Fn(&str) -> bool,
) -> Option<DriverState> {
    match devnode.problem {
        Some(PROBLEM_DISABLED) => Some(DriverState::DisabledDevice),
        Some(code) => Some(DriverState::Problem(code)),
        None if active && held(&devnode.devnode.instance_id) => Some(DriverState::HeldElsewhere),
        None if active => Some(DriverState::Working),
        None if devnode.disabled_endpoint => Some(DriverState::DisabledEndpoint),
        None => Some(DriverState::NoEndpoint),
    }
}

/// The driver's facts from the endpoint list and the scan (module docs): entry 3's devnode state
/// and install facts, entry 4's best state, whether a cable is there, and entry 3's endpoints.
///
/// `held` tells whether another session's CrossFX holds a devnode's lane (its instance id); a held
/// devnode works but is not free, and its endpoints are not this session's to stand on.
pub(crate) fn facts(
    endpoints: &[Endpoint],
    scan: &Scan,
    held: impl Fn(&str) -> bool,
    apo: ApoFacts,
) -> DriverFacts {
    let mut crossfx: Option<DriverState> = None;
    let mut other: Option<DriverState> = None;
    // The driver of the devnode `other`'s state is from (`--status`'s `fxsound_driver.kind`).
    let mut other_kind: Option<DriverKind> = None;
    let mut owned = Vec::new();
    for devnode in &scan.devnodes {
        let on_it = endpoints_of(endpoints, devnode);
        let state = state(devnode, !on_it.is_empty(), &held);
        match scan.ownership(devnode) {
            Ownership::CrossFx => {
                crossfx = best(crossfx, state);
                if state == Some(DriverState::Working) {
                    owned.extend(on_it.iter().map(|endpoint| endpoint.id.clone()));
                }
            }
            Ownership::Other => {
                let was = other;
                other = best(other, state);
                if other != was || other_kind.is_none() {
                    other_kind = Some(devnode.kind);
                }
            }
        }
    }
    // An FxSound endpoint on no devnode the scan found: another program's, as 1.0 took every one.
    let found = |endpoint: &Endpoint| {
        endpoint.devnode().is_some_and(|id| {
            scan.devnodes
                .iter()
                .any(|devnode| id.eq_ignore_ascii_case(devnode.devnode.instance_id.trim()))
        })
    };
    for endpoint in endpoints.iter().filter(|endpoint| {
        endpoint.direction == DeviceDirection::Output
            && endpoint.virtual_kind() == Some(VirtualKind::FxSound)
            && !found(endpoint)
    }) {
        // Its lane may be another session's all the same (the console rule, §4.7).
        let state = if held(endpoint.devnode().unwrap_or_default()) {
            DriverState::HeldElsewhere
        } else {
            DriverState::Working
        };
        let was = other;
        other = best(other, Some(state));
        if other != was {
            // Known by its name alone: which driver it runs was not read.
            other_kind = None;
        }
    }
    owned.sort();
    owned.dedup();
    let install = &scan.install;
    let mode = ModeFacts {
        apo,
        crossfx_driver: CrossfxDriverFacts {
            devnode: crossfx,
            original_installed: install.original_installed,
            arm64: install.arm64,
            edition: install.edition,
            bundled: install.bundled,
            install_failed: fxvad::install_failed(install.outcome),
            recorded: install.record.is_some(),
            restart_pending: fxvad::restart_pending(
                install.outcome,
                install.outcome_time,
                install.boot,
            ),
            outcome: install.outcome,
            restarted_after: fxvad::restarted_after(
                install.outcome,
                install.outcome_time,
                install.boot,
            ),
            installed_version: install
                .record
                .as_ref()
                .and_then(|record| record.installed_version),
            installed_date: install
                .record
                .as_ref()
                .and_then(|record| record.installed_date),
            declined: install.declined,
        },
        other_driver: other,
        other_kind,
        cable: endpoints.iter().any(|endpoint| {
            endpoint.direction == DeviceDirection::Output
                && endpoint.virtual_kind().is_some_and(VirtualKind::is_cable)
        }),
        microphone_cables: super::endpoints::microphone_cables(endpoints),
        // The APO facts carry the console rule themselves; the two stay equal by construction.
        outside_console: apo.outside_console,
    };
    DriverFacts {
        mode,
        owned,
        ours: ours(endpoints, scan),
    }
}

#[cfg(test)]
pub(crate) mod tests;
