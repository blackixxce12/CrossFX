//! The window's side of the hearing check (design R-1).
//!
//! The page is not made yet: its place in the wizard is here, and is this file's alone. Nothing
//! leads to it until [`Wizard::hearing_offered`] says so.

use std::time::Instant;

use crossfx_core::calibration::{OutputCalibration, ProbeReport};
use crossfx_core::i18n::tr;
use crossfx_ui::dialogs::output_calibration::{HEARING_CHECK, HearingAction, HearingView, OcPage};

use super::{Command, Wizard};

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {}

impl Wizard {
    /// Whether the way to the page is shown. Not before the page does what it says: true when it
    /// does, and then only where it applies.
    pub(super) const fn hearing_offered(&self) -> bool {
        false
    }

    /// What the page's controls, and the start page's way to it and switch, ask for.
    pub(super) fn hearing_act(&mut self, action: HearingAction, _now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            HearingAction::Open => {
                if self.page == OcPage::Start && self.hearing_offered() {
                    self.hearing = State::default();
                    self.go(OcPage::Hearing, &mut commands);
                }
            }
            HearingAction::Back => {
                if self.page == OcPage::Hearing {
                    self.go(OcPage::Start, &mut commands);
                    commands.push(Command::Preview(None));
                }
            }
            HearingAction::On(on) => {
                if let Some(mut entry) = self.saved.clone() {
                    entry.hearing_on = on;
                    // The channel check saves its draft whole: it keeps the switch too.
                    self.draft.hearing_on = on;
                    commands.extend(self.store(entry));
                }
            }
        }
        commands
    }

    /// Every tick while the page is open, with the probe's report, after the window took it in.
    pub(super) fn hearing_tick(&mut self, _report: ProbeReport, _now: Instant) -> Vec<Command> {
        Vec::new()
    }

    /// The page's sound was stopped with the page still open — Stop, Escape, the window hidden, the
    /// power or the sound mode changed. The stop itself is asked for already; what is held ("Hold to
    /// compare") is to be let go here.
    pub(super) fn hearing_stopped(&mut self) -> Vec<Command> {
        Vec::new()
    }

    pub(super) fn hearing_view(&self) -> HearingView {
        let State {} = &self.hearing;
        HearingView {}
    }

    /// The start page's switch, for a check that is saved.
    pub(super) fn hearing_switch(&self) -> Option<bool> {
        let entry = self.saved.as_ref()?;
        is_saved(entry).then_some(entry.hearing_on)
    }
}

fn is_saved(entry: &OutputCalibration) -> bool {
    !entry.hearing_left_db.is_empty() || !entry.hearing_right_db.is_empty()
}

/// What plays of it, in the window's words. Never a number: what somebody hears is their own.
///
/// Asked of the spec the lane plays, not of the switch: gains that are all 0, or damaged ones, are
/// saved and switched on and still play nothing.
pub(super) fn summary(entry: &OutputCalibration) -> Option<String> {
    let spec = entry.hearing_spec().ok().flatten();
    spec.map(|_| tr(HEARING_CHECK))
}
