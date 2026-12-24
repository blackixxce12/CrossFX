//! The window's side of the measured microphone's file (design R-2).
//!
//! The page is not made yet: its place in the wizard is here, and is this file's alone. Nothing
//! leads to it until [`Wizard::mic_file_offered`] says so.

use std::time::Instant;

use crossfx_core::calibration::{MeasureFault, MeasureOutcome, OutputCalibration};
use crossfx_core::i18n::tr;
use crossfx_ui::dialogs::output_calibration::{FULL_RANGE, MicFileAction, MicFileView, OcPage};

use super::{Command, Wizard};

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {}

impl Wizard {
    /// Whether the way to the page is shown. Not before the page does what it says: true when it
    /// does, and then only where it applies.
    pub(super) const fn mic_file_offered(&self) -> bool {
        false
    }

    /// What the page's controls, the measurement page's way to it and the start page's switch ask
    /// for.
    pub(super) fn mic_file_act(&mut self, action: MicFileAction, _now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            MicFileAction::Open => {
                if self.page == OcPage::Measure && self.mic_file_offered() {
                    self.mic_file = State::default();
                    self.go(OcPage::MicFile, &mut commands);
                }
            }
            MicFileAction::Back => {
                if self.page == OcPage::MicFile {
                    self.go(OcPage::Measure, &mut commands);
                }
            }
            MicFileAction::ResponseOn(on) => {
                if self.timing_editable()
                    && let Some(mut entry) = self.saved.clone()
                {
                    entry.response_on = on;
                    self.draft.response_on = on;
                    commands.extend(self.store(entry));
                }
            }
        }
        commands
    }

    /// A file chosen, dropped or pasted while the page is open ([`Wizard::import`]).
    pub(super) fn mic_file_import(
        &mut self,
        _name: Option<&str>,
        _bytes: Option<&[u8]>,
    ) -> Vec<Command> {
        Vec::new()
    }

    /// A full-range measurement (`MeasureKind::Full`) came to an end, whatever page is open.
    pub(super) fn full_measured(
        &mut self,
        _outcome: Result<MeasureOutcome, MeasureFault>,
    ) -> Vec<Command> {
        Vec::new()
    }

    pub(super) fn mic_file_view(&self) -> MicFileView {
        let State {} = &self.mic_file;
        MicFileView {}
    }

    /// The start page's switch, for a response that is saved.
    pub(super) fn response_switch(&self) -> Option<bool> {
        let entry = self.saved.as_ref()?;
        is_saved(entry).then_some(entry.response_on)
    }
}

fn is_saved(entry: &OutputCalibration) -> bool {
    !entry.response_left.is_empty() || !entry.response_right.is_empty()
}

/// What plays of the full-range response, in the window's words: asked of the spec the lane plays,
/// as for the hearing check. Filters that are each in range and together need too low a preamp
/// are a spec and do not play; whoever saves a response asks `verify_response` first, which is too
/// slow for a tooltip.
pub(super) fn summary(entry: &OutputCalibration) -> Option<String> {
    let spec = entry.response_spec().ok().flatten();
    spec.map(|_| tr(FULL_RANGE))
}
