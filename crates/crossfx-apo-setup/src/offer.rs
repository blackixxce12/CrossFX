//! What the installers may offer on this computer, the one place that knows: the setup program
//! asks with the read-only verb `offer`, the `.msi`'s page through the same [`apo_offer`], linked
//! into its custom-action DLL. Neither keeps a condition of its own, so what the page greys out is
//! what `register --from-installer` refuses. Nothing here writes, needs elevation or the install
//! folder: the question comes before any file is copied.
//!
//! The answer names its item (`apo`), so that another item can be answered in the same form.

use crate::decide::{
    self, DriverOutcome, FromInstallerAction, FromInstallerInput, SavedAudioMode, Verdict,
    decide_from_installer, evaluate_endpoint, fxvad_driver_present, host_refusal, is_windows_11,
};
use crate::engine::previous_registration;
use crate::os::{JournalRead, NativeArch, Os, OsError};

/// The installers' name of the APO's item.
pub const APO_ITEM: &str = "apo";
/// The reason when no playback device can take the APO: `register` would change nothing. The
/// other reasons are [`host_refusal`]'s.
pub const NO_DEVICE: &str = "no_device";

/// The answer about one item of the installers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The item's name.
    pub item: &'static str,
    /// Why this computer cannot have it (a short code); `None` when it can.
    pub refusal: Option<&'static str>,
    /// It is set up already: an installer run renews it whatever the box says.
    pub installed: bool,
    /// What an installer that is told nothing would do, as long as this run installs no driver.
    pub default_on: bool,
}

impl Offer {
    /// The lines the setup program reads (`setup.<item>.<key>=<value>`).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let line = |key: &str, value: &str| format!("setup.{}.{key}={value}", self.item);
        let flag = |value: bool| if value { "1" } else { "0" };
        vec![
            line("offered", flag(self.refusal.is_none())),
            line("reason", self.refusal.unwrap_or("")),
            line("installed", flag(self.installed)),
            line("default", flag(self.default_on)),
        ]
    }

    /// Whether the box starts ticked: always over an item that is set up, and otherwise the
    /// installer's own default, which gives way to a driver that will play (`driver_plays`).
    #[must_use]
    pub const fn ticked(&self, driver_plays: bool) -> bool {
        self.refusal.is_none() && (self.installed || (self.default_on && !driver_plays))
    }
}

/// Whether the installers may offer the render APO here, and what they would do by themselves.
/// The admin-only journal only refines `installed`; without the right to read it the readable
/// state and the devices' lists decide.
///
/// # Errors
/// A fact about this computer could not be read: the installers then offer nothing.
pub fn apo_offer<O: Os>(os: &mut O, default_on: bool) -> Result<Offer, OsError> {
    let host = os.host_facts()?;
    let refused = |refusal| Offer {
        item: APO_ITEM,
        refusal: Some(refusal),
        installed: false,
        default_on: false,
    };
    // Before the devices: on such a computer nothing about them matters.
    if let Some(refusal) = host_refusal(&host) {
        return Ok(refused(refusal));
    }
    let endpoints = os.list_endpoints()?;
    let state = os.read_state()?;
    let journal = match os.read_journal() {
        Ok(JournalRead::Present(journal)) => Some(journal),
        _ => None,
    };
    let installed = previous_registration(journal.as_ref(), state.as_ref(), &endpoints);
    let usable = endpoints.iter().any(|ep| {
        matches!(
            evaluate_endpoint(ep, &mut |cls| os.machine_clsid_registered(cls)),
            Verdict::Eligible(_)
        )
    });
    if !installed && !usable {
        return Ok(refused(NO_DEVICE));
    }
    let action = decide_from_installer(FromInstallerInput {
        win11: is_windows_11(host.windows_build),
        x64: host.native_arch == NativeArch::X64,
        sac: host.sac_enforcing,
        driver_outcome: DriverOutcome::NotRun,
        pnp_fxsound_working: fxvad_driver_present(&endpoints),
        existing_registration: installed,
        removed_by_user: state.is_some_and(|s| s.removed_by_user),
        saved_mode: SavedAudioMode::from_saved(os.saved_audio_mode()),
        default_on,
    });
    Ok(Offer {
        item: APO_ITEM,
        refusal: None,
        installed,
        default_on: action == FromInstallerAction::Register,
    })
}

/// [`apo_offer`] on this computer, with the build's default.
///
/// # Errors
/// As [`apo_offer`].
pub fn apo_offer_here() -> Result<Offer, OsError> {
    apo_offer(&mut crate::win::WindowsOs::new(), decide::APO_DEFAULT_ON)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ItemChoice;
    use crate::decide::decide_with_choice;
    use crate::fake::{FakeOs, bare_endpoint};
    use crate::os::EngineState;

    const GUID: &str = "{11111111-1111-4111-8111-111111111111}";

    fn fake() -> FakeOs {
        let mut fake = FakeOs::default();
        fake.endpoints.push(bare_endpoint(GUID));
        fake
    }

    fn ask(fake: &mut FakeOs) -> Offer {
        apo_offer(fake, true).expect("an answer")
    }

    #[test]
    fn a_computer_the_apo_cannot_run_on_is_refused_with_its_reason() {
        type Case = (&'static str, fn(&mut FakeOs));
        let cases: [Case; 8] = [
            ("windows_10", |f| f.host.windows_build = Some(19_045)),
            ("windows_10", |f| f.host.windows_build = Some(21_999)),
            ("windows_10", |f| f.host.windows_build = None),
            ("arm64", |f| f.host.native_arch = NativeArch::Arm64),
            ("not_x64", |f| f.host.native_arch = NativeArch::Other),
            ("smart_app_control", |f| f.host.sac_enforcing = true),
            ("console_sid_missing", |f| f.host.console_user_sid = None),
            ("no_device", |f| f.endpoints.clear()),
        ];
        for (reason, spoil) in cases {
            let mut fake = fake();
            spoil(&mut fake);
            let offer = ask(&mut fake);
            assert_eq!(offer.refusal, Some(reason));
            assert!(!offer.ticked(false), "{reason}");
            assert_eq!(
                offer.lines(),
                [
                    "setup.apo.offered=0".to_owned(),
                    format!("setup.apo.reason={reason}"),
                    "setup.apo.installed=0".to_owned(),
                    "setup.apo.default=0".to_owned(),
                ]
            );
        }
        let mut fake = fake();
        fake.host.windows_build = Some(22_000);
        assert_eq!(ask(&mut fake).refusal, None);
    }

    #[test]
    fn what_the_page_refuses_register_refuses_even_when_told_to() {
        for (win11, x64, sac) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
            (true, true, false),
        ] {
            let mut fake = fake();
            fake.host.windows_build = Some(if win11 { 26_100 } else { 19_045 });
            fake.host.native_arch = if x64 {
                NativeArch::X64
            } else {
                NativeArch::Arm64
            };
            fake.host.sac_enforcing = sac;
            let action = decide_with_choice(
                FromInstallerInput {
                    win11,
                    x64,
                    sac,
                    driver_outcome: DriverOutcome::NotRun,
                    pnp_fxsound_working: false,
                    existing_registration: false,
                    removed_by_user: false,
                    saved_mode: SavedAudioMode::Auto,
                    default_on: true,
                },
                ItemChoice::On,
            );
            assert_eq!(
                ask(&mut fake).refusal.is_none(),
                action == FromInstallerAction::Register
            );
        }
    }

    #[test]
    fn the_default_is_what_the_installer_does_by_itself() {
        let offer = ask(&mut fake());
        assert_eq!((offer.installed, offer.default_on), (false, true));
        assert!(offer.ticked(false));
        assert!(!offer.ticked(true), "the driver comes first");

        // Removed by the user, another output chosen, a driver that works: not by itself.
        let spoils: [fn(&mut FakeOs); 3] = [
            |f| {
                let mut state = EngineState::fresh("1.2.2", 1, 1, 1);
                state.removed_by_user = true;
                f.state = Some(state);
            },
            |f| f.saved_audio_mode = Some("cable".into()),
            |f| {
                let mut driver = bare_endpoint("{22222222-2222-4222-8222-222222222222}");
                driver.service = Some("fxvad".into());
                f.endpoints.push(driver);
            },
        ];
        for spoil in spoils {
            let mut fake = fake();
            spoil(&mut fake);
            let offer = ask(&mut fake);
            assert_eq!(offer.refusal, None);
            assert!(!offer.ticked(false));
        }

        // Set up already: ticked beside a driver too, and with no device at hand.
        let mut fake = fake();
        let mut state = EngineState::fresh("1.2.2", 1, 1, 1);
        state.registered = true;
        fake.state = Some(state);
        fake.endpoints.clear();
        let offer = ask(&mut fake);
        assert!(offer.installed && offer.ticked(true));
    }

    #[test]
    fn the_question_writes_nothing_and_needs_no_right_to_the_journal() {
        let mut fake = fake();
        fake.fail_read_journal = true;
        fake.clear_log();
        assert!(ask(&mut fake).ticked(false));
        for call in &fake.log {
            assert!(
                [
                    "host_facts",
                    "list_endpoints",
                    "read_state",
                    "read_journal",
                    "machine_clsid_registered",
                    "saved_audio_mode",
                ]
                .iter()
                .any(|read| call.starts_with(read)),
                "{call}"
            );
        }
        fake.fail_read_state = true;
        assert!(apo_offer(&mut fake, true).is_err());
    }
}
