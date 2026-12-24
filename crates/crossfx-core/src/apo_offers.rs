//! What stands between a device and CrossFX's effect, and what the user can agree to about it:
//! the app's reading of the elevated helper's `plan --json`, and the switches of the helper that
//! carry the user's consent.
//!
//! The helper is the only judge. Every "available" in its plan is the answer of the planner its
//! `repair` runs, so nothing here looks at Windows a second time; this module only knows which
//! answers go together. The helper changes one thing only when all it needs is asked for at once:
//! no effect runs while the audio enhancements are off, and beside the maker's effects one must
//! say how. [`DevicePlan::request`] is that rule, and it never adds a consent the user did not
//! give — it says which one is [`Missing`]. The one switch it adds on its own takes something of
//! CrossFX's back: RAW goes off where CrossFX's effect is to run beside the maker's.

use serde::Deserialize;

use crate::apo::{MODE_RAW_U128, MicApo, canonical_endpoint_guid, mic_apo_processes};
use crate::apo_vendor::VendorMode;

/// The reason of a RAW offer that only "beside the maker's effects" stands against.
pub const RAW_BESIDE_VENDOR: &str = "raw_beside_vendor";

/// The maker's own effects of a microphone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct VendorOffer {
    /// It has some, also while CrossFX's effect runs instead of them.
    pub present: bool,
    /// The key of the [`VendorMode`] CrossFX's effect is set up in, if in either.
    #[serde(default)]
    pub mode: Option<String>,
    /// "Beside" would work.
    pub beside: bool,
    /// "Instead" would work.
    pub instead: bool,
}

impl VendorOffer {
    /// How CrossFX's effect is set up with them now.
    #[must_use]
    pub fn chosen(&self) -> Option<VendorMode> {
        self.mode.as_deref().and_then(VendorMode::from_key)
    }

    /// Whether `mode` would work.
    #[must_use]
    pub const fn allows(&self, mode: VendorMode) -> bool {
        match mode {
            VendorMode::Beside => self.beside,
            VendorMode::Instead => self.instead,
        }
    }
}

/// The effect for programs that ask for the raw microphone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct RawOffer {
    /// The user chose it.
    pub on: bool,
    /// It could be switched on.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Windows' "audio enhancements" of a device.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct EnhancementsOffer {
    /// They are off, so that no effect runs on the device.
    pub off: bool,
    /// The helper could switch them on.
    pub can_turn_on: bool,
    /// CrossFX switched them on; its removal switches them off again.
    pub changed_by_crossfx: bool,
}

/// Exclusive control of a device.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct ExclusiveOffer {
    /// Windows lets programs take it; `None`: it could not be read.
    #[serde(default)]
    pub allowed: Option<bool>,
    /// CrossFX forbade it; its removal allows it again.
    pub blocked_by_crossfx: bool,
    /// The helper could forbid it.
    pub available: bool,
}

impl ExclusiveOffer {
    /// Whether programs are kept from it now, by CrossFX or by the user's own switch in Windows.
    #[must_use]
    pub fn blocked(&self) -> bool {
        self.allowed == Some(false)
    }
}

/// The same microphone in the port it was plugged into before.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct PreviousPort {
    /// Its endpoint there.
    pub guid: String,
    /// Its name there.
    #[serde(default)]
    pub name: String,
}

/// What can be agreed to about one device. An output has the two Windows switches only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Offers {
    /// Windows has the device connected; an output's plan does not say.
    #[serde(default)]
    pub connected: Option<bool>,
    /// The maker's effects; microphones only.
    #[serde(default)]
    pub vendor_effects: Option<VendorOffer>,
    /// RAW; microphones only.
    #[serde(default)]
    pub raw: Option<RawOffer>,
    /// The enhancements switch.
    pub enhancements: EnhancementsOffer,
    /// Exclusive control.
    pub exclusive: ExclusiveOffer,
    /// The former port, where taking its set-up over would work; microphones only.
    #[serde(default)]
    pub previous_port: Option<PreviousPort>,
}

/// One device of the helper's plan.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct DevicePlan {
    /// Its endpoint GUID, as the registry names it.
    pub guid: String,
    /// Its name.
    #[serde(default)]
    pub name: String,
    /// CrossFX's effect can be set up on it as things are, or is.
    pub eligible: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// CrossFX's effect is set up on it.
    #[serde(rename = "already_listed")]
    pub listed: bool,
    /// It is, and waits for Windows' audio to start again.
    #[serde(default)]
    pub restart_pending: bool,
    /// What can be agreed to.
    #[serde(rename = "setup")]
    pub offers: Offers,
}

/// What the user agreed to about one device. Nothing in it is ever ticked for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Consent {
    /// Turn Windows' audio enhancements on.
    pub enhancements: bool,
    /// Run with the maker's effects this way.
    pub effects: Option<VendorMode>,
    /// Process the programs that ask for the raw microphone, or no longer.
    pub raw: Option<bool>,
    /// Keep programs from exclusive control, or no longer.
    pub exclusive_blocked: Option<bool>,
    /// Take over the set-up of the port the microphone was in before.
    pub previous_port: bool,
}

/// The side of a device, which decides the names of the helper's switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// A microphone.
    Microphone,
    /// A playback device.
    Output,
}

/// Why what the user ticked cannot be asked of the helper yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Missing {
    /// The device is not connected.
    Device,
    /// The audio enhancements are off, and turning them on is not agreed to.
    Enhancements,
    /// The maker's effects are there, and how to run with them is not chosen.
    Effects,
    /// Nothing would change.
    Change,
    /// Something else stands in the way, which no consent removes.
    Refused,
}

impl Consent {
    /// Whether nothing is agreed to.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The helper's switches for it. Compiled-in words only: no device and no path ever goes
    /// through the command line.
    #[must_use]
    pub fn switches(&self, side: Side) -> Vec<&'static str> {
        let mut out = Vec::new();
        if side == Side::Output {
            if self.enhancements {
                out.push("--output-enhancements=on");
            }
            match self.exclusive_blocked {
                Some(true) => out.push("--output-exclusive=block"),
                Some(false) => out.push("--output-exclusive=allow"),
                None => {}
            }
            return out;
        }
        if self.previous_port {
            out.push("--microphone-previous-port");
        }
        if self.enhancements {
            out.push("--microphone-enhancements=on");
        }
        match self.effects {
            Some(VendorMode::Beside) => out.push("--microphone-effects=beside"),
            Some(VendorMode::Instead) => out.push("--microphone-effects=instead"),
            None => {}
        }
        match self.raw {
            Some(true) => out.push("--microphone-raw=on"),
            Some(false) => out.push("--microphone-raw=off"),
            None => {}
        }
        match self.exclusive_blocked {
            Some(true) => out.push("--microphone-exclusive=block"),
            Some(false) => out.push("--microphone-exclusive=allow"),
            None => {}
        }
        out
    }

    /// Whether Windows' audio has to start again for it on `device`. Exclusive control is asked
    /// about whenever a program opens the device; everything else is read as the effect is loaded.
    #[must_use]
    pub fn restarts_audio(&self, device: &DevicePlan) -> bool {
        !device.listed
            || !Self {
                exclusive_blocked: None,
                ..*self
            }
            .is_empty()
    }

    /// Whether a later plan of the device shows all of it carried out. The helper's exit code
    /// alone does not say so: a microphone unplugged meanwhile is "nothing to do" to it.
    #[must_use]
    pub fn met_by(&self, device: &DevicePlan) -> bool {
        let offers = &device.offers;
        let effects = offers.vendor_effects.as_ref().and_then(VendorOffer::chosen);
        let raw = offers.raw.as_ref().is_some_and(|raw| raw.on);
        device.listed
            && !(self.enhancements && offers.enhancements.off)
            && self.effects.is_none_or(|mode| effects == Some(mode))
            && self.raw.is_none_or(|on| on == raw)
            && self
                .exclusive_blocked
                .is_none_or(|blocked| offers.exclusive.allowed == Some(!blocked))
    }
}

impl DevicePlan {
    /// Windows has the device connected, as far as the plan says.
    #[must_use]
    pub fn connected(&self) -> bool {
        self.offers.connected != Some(false)
    }

    /// The maker has effects of its own on it.
    #[must_use]
    pub fn has_vendor_effects(&self) -> bool {
        self.offers
            .vendor_effects
            .as_ref()
            .is_some_and(|vendor| vendor.present)
    }

    /// How CrossFX's effect would run with the maker's once `consent` is carried out.
    #[must_use]
    pub fn effects_after(&self, consent: &Consent) -> Option<VendorMode> {
        let vendor = self.offers.vendor_effects.as_ref()?;
        consent.effects.or_else(|| vendor.chosen())
    }

    /// Whether RAW is shown at all: only where the effect of this build processes such streams,
    /// or where it is on and has to be got rid of.
    #[must_use]
    pub fn shows_raw(&self, mic_apo: MicApo) -> bool {
        self.offers
            .raw
            .as_ref()
            .is_some_and(|raw| raw.on || mic_apo_processes(MODE_RAW_U128, mic_apo))
    }

    /// Whether RAW could be switched on together with the rest of `consent`.
    #[must_use]
    pub fn can_raw(&self, consent: &Consent, mic_apo: MicApo) -> bool {
        let Some(raw) = &self.offers.raw else {
            return false;
        };
        mic_apo_processes(MODE_RAW_U128, mic_apo)
            && self.effects_after(consent) != Some(VendorMode::Beside)
            && (raw.available
                // Judged with the mode of now; the user is about to leave it.
                || (raw.reason.as_deref() == Some(RAW_BESIDE_VENDOR)
                    && consent.effects == Some(VendorMode::Instead)))
    }

    /// Whether anything at all can be agreed to, or taken back.
    #[must_use]
    pub fn has_offers(&self) -> bool {
        let offers = &self.offers;
        offers.enhancements.can_turn_on
            || offers.exclusive.available
            || offers.exclusive.blocked_by_crossfx
            || offers.previous_port.is_some()
            || offers
                .vendor_effects
                .as_ref()
                .is_some_and(|vendor| vendor.beside || vendor.instead)
            || offers
                .raw
                .as_ref()
                .is_some_and(|raw| raw.on || raw.available)
    }

    /// What to ask of the helper for what the user ticked: without what is so already, and with
    /// RAW switched off where it cannot stay.
    ///
    /// # Errors
    /// What is [`Missing`] for the helper to do any of it.
    pub fn request(&self, ticked: &Consent, mic_apo: MicApo) -> Result<Consent, Missing> {
        let offers = &self.offers;
        if let Some(missing @ (Missing::Device | Missing::Refused)) = self.first_missing() {
            return Err(missing);
        }
        let mut asked = Consent {
            enhancements: ticked.enhancements && offers.enhancements.off,
            effects: ticked.effects.filter(|&mode| {
                offers
                    .vendor_effects
                    .as_ref()
                    .is_some_and(|vendor| vendor.present && vendor.chosen() != Some(mode))
            }),
            raw: ticked
                .raw
                .filter(|&on| offers.raw.as_ref().is_some_and(|raw| raw.on != on)),
            exclusive_blocked: ticked
                .exclusive_blocked
                .filter(|&blocked| offers.exclusive.allowed == Some(blocked)),
            previous_port: ticked.previous_port && offers.previous_port.is_some(),
        };
        if self.effects_after(&asked) == Some(VendorMode::Beside) {
            asked.raw = offers
                .raw
                .as_ref()
                .is_some_and(|raw| raw.on)
                .then_some(false);
        }
        if asked.is_empty() && (self.listed || !self.eligible) {
            // An ordinary set-up asks for nothing beyond itself; there is none to make here.
            return Err(self.first_missing().unwrap_or(Missing::Change));
        }
        if offers.enhancements.off && !asked.enhancements {
            return Err(Missing::Enhancements);
        }
        if self.has_vendor_effects() && self.effects_after(&asked).is_none() && !asked.previous_port
        {
            return Err(Missing::Effects);
        }
        let refused = (asked.enhancements && !offers.enhancements.can_turn_on)
            || asked.effects.is_some_and(|mode| {
                !offers
                    .vendor_effects
                    .as_ref()
                    .is_some_and(|vendor| vendor.allows(mode))
            })
            || (asked.raw == Some(true) && !self.can_raw(&asked, mic_apo))
            || (asked.exclusive_blocked == Some(true) && !offers.exclusive.available);
        if refused {
            return Err(Missing::Refused);
        }
        Ok(asked)
    }

    /// The first thing without which CrossFX's effect cannot run here at all, as nothing is
    /// agreed to; `None` where nothing stands in its way.
    #[must_use]
    pub fn first_missing(&self) -> Option<Missing> {
        let offers = &self.offers;
        if !self.connected() {
            Some(Missing::Device)
        } else if offers.enhancements.off {
            Some(if offers.enhancements.can_turn_on {
                Missing::Enhancements
            } else {
                Missing::Refused
            })
        } else if self.has_vendor_effects() && self.effects_after(&Consent::default()).is_none() {
            let vendor = offers.vendor_effects.as_ref();
            Some(
                if vendor.is_some_and(|vendor| vendor.beside || vendor.instead) {
                    Missing::Effects
                } else {
                    Missing::Refused
                },
            )
        } else if !self.eligible {
            Some(Missing::Refused)
        } else {
            None
        }
    }
}

/// Whether two endpoint ids, each a bare GUID or Windows' whole id, name one endpoint.
#[must_use]
pub fn same_endpoint(a: &str, b: &str) -> bool {
    match (canonical_endpoint_guid(a), canonical_endpoint_guid(b)) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
        _ => false,
    }
}

/// The helper's plan, as far as the app asks about it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct EffectPlan {
    /// The helper's version.
    pub version: String,
    /// Why this computer cannot have the effect at all (`windows_10`, `smart_app_control`, …).
    #[serde(default)]
    pub refusal: Option<String>,
    /// `absent`, `present` or `unreadable`: what CrossFX changed on the user's word before.
    pub settings_record: String,
    /// The playback devices.
    #[serde(rename = "endpoints")]
    pub outputs: Vec<DevicePlan>,
    /// The microphones.
    #[serde(rename = "capture_endpoints")]
    pub microphones: Vec<DevicePlan>,
}

/// Why there is no plan to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanFailure {
    /// The helper is not there: a copy that was not installed, or a damaged installation.
    Missing,
    /// The helper belongs to a CrossFX that does not know these choices; its version.
    OldHelper(String),
    /// It did not answer in time, failed, or said something that is no plan.
    Unreadable,
}

/// Where the app's reading of the plan stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PlanReading {
    /// Nobody asked yet.
    #[default]
    Unknown,
    /// The helper is asked now.
    Reading,
    /// The plan of the device looked at; `None`: the helper does not see that device.
    Device(Box<Option<DevicePlan>>),
    /// There is no plan.
    Failed(PlanFailure),
}

impl EffectPlan {
    /// The device of an endpoint id in either of its forms.
    #[must_use]
    pub fn device(&self, side: Side, endpoint: &str) -> Option<&DevicePlan> {
        let devices = match side {
            Side::Microphone => &self.microphones,
            Side::Output => &self.outputs,
        };
        devices
            .iter()
            .find(|device| same_endpoint(&device.guid, endpoint))
    }

    /// Whether the record of earlier changes is damaged or of a newer version, so that nothing
    /// that needs it can be set up.
    #[must_use]
    pub fn record_unreadable(&self) -> bool {
        self.settings_record == "unreadable"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIC: MicApo = MicApo::Default;

    fn plan(vendor: Option<VendorOffer>, off: bool) -> DevicePlan {
        let vendor = vendor.unwrap_or_default();
        DevicePlan {
            guid: "{11111111-2222-3333-4444-555555555555}".to_owned(),
            name: "Microphone".to_owned(),
            eligible: !off && (!vendor.present || vendor.mode.is_some()),
            reason: None,
            listed: false,
            restart_pending: false,
            offers: Offers {
                connected: Some(true),
                raw: Some(RawOffer {
                    on: false,
                    available: vendor.chosen() != Some(VendorMode::Beside),
                    reason: (vendor.chosen() == Some(VendorMode::Beside))
                        .then(|| RAW_BESIDE_VENDOR.to_owned()),
                }),
                vendor_effects: Some(vendor),
                enhancements: EnhancementsOffer {
                    off,
                    can_turn_on: off,
                    changed_by_crossfx: false,
                },
                exclusive: ExclusiveOffer {
                    allowed: Some(true),
                    blocked_by_crossfx: false,
                    available: true,
                },
                previous_port: None,
            },
        }
    }

    fn vendor(mode: Option<VendorMode>) -> Option<VendorOffer> {
        Some(VendorOffer {
            present: true,
            mode: mode.map(|mode| mode.key().to_owned()),
            beside: true,
            instead: true,
        })
    }

    fn effects(mode: VendorMode) -> Consent {
        Consent {
            effects: Some(mode),
            ..Consent::default()
        }
    }

    #[test]
    fn an_ordinary_microphone_needs_no_consent_and_one_set_up_nothing_at_all() {
        let mut device = plan(None, false);
        let nothing = Consent::default();
        assert_eq!(device.first_missing(), None);
        assert_eq!(device.request(&nothing, MIC), Ok(nothing));
        assert!(nothing.switches(Side::Microphone).is_empty());
        assert!(nothing.restarts_audio(&device));
        device.listed = true;
        assert_eq!(device.request(&nothing, MIC), Err(Missing::Change));
        assert!(!nothing.restarts_audio(&device));
    }

    #[test]
    fn every_consent_is_asked_for_by_itself() {
        let both = plan(vendor(None), true);
        assert_eq!(both.first_missing(), Some(Missing::Enhancements));
        assert_eq!(
            both.request(&Consent::default(), MIC),
            Err(Missing::Enhancements)
        );
        assert_eq!(
            both.request(&effects(VendorMode::Instead), MIC),
            Err(Missing::Enhancements)
        );
        let on = Consent {
            enhancements: true,
            ..Consent::default()
        };
        assert_eq!(both.request(&on, MIC), Err(Missing::Effects));
        let all = Consent {
            effects: Some(VendorMode::Beside),
            ..on
        };
        assert_eq!(both.request(&all, MIC), Ok(all));
        assert_eq!(
            all.switches(Side::Microphone),
            [
                "--microphone-enhancements=on",
                "--microphone-effects=beside"
            ]
        );
    }

    #[test]
    fn what_is_so_already_is_not_asked_for_again() {
        let mut device = plan(vendor(Some(VendorMode::Instead)), false);
        device.listed = true;
        let same = Consent {
            enhancements: true,
            effects: Some(VendorMode::Instead),
            raw: Some(false),
            exclusive_blocked: Some(false),
            previous_port: true,
        };
        assert_eq!(device.request(&same, MIC), Err(Missing::Change));
        let block = Consent {
            exclusive_blocked: Some(true),
            ..same
        };
        let asked = device.request(&block, MIC).unwrap();
        assert_eq!(
            asked.switches(Side::Microphone),
            ["--microphone-exclusive=block"]
        );
        assert!(!asked.restarts_audio(&device), "a switch alone");
        device.listed = false;
        assert!(asked.restarts_audio(&device), "the set-up goes with it");
    }

    #[test]
    fn raw_goes_off_beside_the_makers_effects_and_on_only_where_it_works() {
        let raw = Consent {
            raw: Some(true),
            ..Consent::default()
        };
        let mut device = plan(vendor(Some(VendorMode::Beside)), false);
        device.listed = true;
        assert!(!device.can_raw(&raw, MIC));
        assert_eq!(device.request(&raw, MIC), Err(Missing::Change));
        let leaving = Consent {
            effects: Some(VendorMode::Instead),
            ..raw
        };
        assert_eq!(device.request(&leaving, MIC), Ok(leaving));

        let mut device = plan(vendor(Some(VendorMode::Instead)), false);
        device.listed = true;
        device.offers.raw.as_mut().unwrap().on = true;
        assert_eq!(
            device
                .request(&effects(VendorMode::Beside), MIC)
                .unwrap()
                .switches(Side::Microphone),
            ["--microphone-effects=beside", "--microphone-raw=off"]
        );

        // A build whose effect passes RAW streams through offers nothing about them, except the
        // way back.
        let other = MicApo::CommunicationsOnly;
        let mut device = plan(None, false);
        assert!(device.shows_raw(MIC) && !device.shows_raw(other));
        assert_eq!(device.request(&raw, other), Err(Missing::Refused));
        device.offers.raw.as_mut().unwrap().on = true;
        assert!(device.shows_raw(other));
    }

    #[test]
    fn what_no_consent_removes_is_refused() {
        let mut device = plan(None, false);
        device.eligible = false;
        device.reason = Some("device_format".to_owned());
        device.offers.exclusive.available = false;
        device.offers.raw = Some(RawOffer::default());
        assert_eq!(device.first_missing(), Some(Missing::Refused));
        assert!(!device.has_offers());
        for consent in [
            Consent::default(),
            Consent {
                exclusive_blocked: Some(true),
                ..Consent::default()
            },
        ] {
            assert_eq!(device.request(&consent, MIC), Err(Missing::Refused));
        }
        let mut stuck = plan(None, true);
        stuck.offers.enhancements.can_turn_on = false;
        assert_eq!(stuck.first_missing(), Some(Missing::Refused));
        let mut gone = plan(None, false);
        gone.offers.connected = Some(false);
        assert_eq!(gone.request(&Consent::default(), MIC), Err(Missing::Device));
        let mut one = plan(vendor(None), false);
        one.offers.vendor_effects.as_mut().unwrap().beside = false;
        assert_eq!(
            one.request(&effects(VendorMode::Beside), MIC),
            Err(Missing::Refused)
        );
    }

    #[test]
    fn a_former_port_brings_its_own_answer_about_the_makers_effects() {
        let mut device = plan(vendor(None), false);
        device.offers.previous_port = Some(PreviousPort::default());
        let port = Consent {
            previous_port: true,
            ..Consent::default()
        };
        assert_eq!(device.request(&port, MIC), Ok(port));
        assert_eq!(
            port.switches(Side::Microphone),
            ["--microphone-previous-port"]
        );
    }

    #[test]
    fn carried_out_is_what_a_later_plan_shows_not_what_the_exit_code_says() {
        let asked = Consent {
            effects: Some(VendorMode::Instead),
            raw: Some(true),
            exclusive_blocked: Some(true),
            ..Consent::default()
        };
        let mut device = plan(vendor(Some(VendorMode::Instead)), false);
        device.offers.raw.as_mut().unwrap().on = true;
        device.offers.exclusive.allowed = Some(false);
        assert!(!asked.met_by(&device), "not set up");
        device.listed = true;
        assert!(asked.met_by(&device));
        for spoil in [
            |device: &mut DevicePlan| device.offers.raw.as_mut().unwrap().on = false,
            |device: &mut DevicePlan| device.offers.exclusive.allowed = None,
            |device: &mut DevicePlan| device.offers.vendor_effects = None,
        ] {
            let mut device = device.clone();
            spoil(&mut device);
            assert!(!asked.met_by(&device));
        }
    }

    #[test]
    fn an_output_has_the_two_switches_of_windows() {
        let device = DevicePlan {
            eligible: false,
            offers: Offers {
                enhancements: EnhancementsOffer {
                    off: true,
                    can_turn_on: true,
                    changed_by_crossfx: false,
                },
                exclusive: ExclusiveOffer {
                    allowed: Some(true),
                    blocked_by_crossfx: false,
                    available: true,
                },
                ..Offers::default()
            },
            ..DevicePlan::default()
        };
        assert!(!device.shows_raw(MIC));
        let asked = Consent {
            enhancements: true,
            exclusive_blocked: Some(true),
            ..Consent::default()
        };
        assert_eq!(device.request(&asked, MIC), Ok(asked));
        assert_eq!(
            asked.switches(Side::Output),
            ["--output-enhancements=on", "--output-exclusive=block"]
        );
    }

    #[test]
    fn a_device_is_found_by_either_form_of_its_id() {
        let plan = EffectPlan {
            microphones: vec![plan(None, false)],
            ..EffectPlan::default()
        };
        for id in [
            "{11111111-2222-3333-4444-555555555555}",
            "{0.0.1.00000000}.{11111111-2222-3333-4444-555555555555}",
        ] {
            assert!(plan.device(Side::Microphone, id).is_some());
            assert!(plan.device(Side::Output, id).is_none());
        }
        assert!(plan.device(Side::Microphone, "").is_none());
        assert!(same_endpoint(
            "{0.0.1.00000000}.{AAAAAAAA-2222-3333-4444-555555555555}",
            "{aaaaaaaa-2222-3333-4444-555555555555}"
        ));
        assert!(!same_endpoint("", ""));
    }
}
