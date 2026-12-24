//! The window's side of the subwoofer's alignment (design R-4).
//!
//! The page is not made yet: its place in the wizard is here, and is this file's alone. Nothing
//! leads to it until [`Wizard::subwoofer_offered`] says so.

use std::time::Instant;

use crossfx_core::calibration::{MeasureFault, MeasureOutcome};
use crossfx_ui::dialogs::output_calibration::{OcPage, SubwooferAction, SubwooferView};

use super::{Command, Wizard};

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {}

impl Wizard {
    /// Whether the way to the page is shown. Not before the page does what it says: true when it
    /// does, and then only where it applies.
    pub(super) const fn subwoofer_offered(&self) -> bool {
        false
    }

    /// What the page's controls, and the measurement page's way to it, ask for.
    pub(super) fn subwoofer_act(&mut self, action: SubwooferAction, _now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            SubwooferAction::Open => {
                if self.page == OcPage::Measure && self.subwoofer_offered() {
                    self.subwoofer = State::default();
                    self.go(OcPage::Subwoofer, &mut commands);
                }
            }
            SubwooferAction::Back => {
                if self.page == OcPage::Subwoofer {
                    self.go(OcPage::Measure, &mut commands);
                }
            }
        }
        commands
    }

    /// The subwoofer's measurement (`MeasureKind::Sub`) came to an end, whatever page is open.
    pub(super) fn sub_measured(
        &mut self,
        _outcome: Result<MeasureOutcome, MeasureFault>,
    ) -> Vec<Command> {
        Vec::new()
    }

    pub(super) fn subwoofer_view(&self) -> SubwooferView {
        let State {} = &self.subwoofer;
        SubwooferView {}
    }
}
