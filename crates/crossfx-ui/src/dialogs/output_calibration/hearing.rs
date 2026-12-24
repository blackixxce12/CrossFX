//! The page of the hearing check (design R-1).
//!
//! Its place in the window only: what it draws, what it needs to know ([`HearingView`]) and what its
//! controls ask for ([`HearingAction`]) are to come, and are this file's alone. Until the application
//! offers it (`crossfx-app`'s `output_calibration::hearing`), nothing in the window leads here.

use super::{BACK, OPEN_HEARING, OcAction, Page};
use crossfx_core::i18n::tr;

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HearingView {}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HearingAction {
    /// The way here from the start page.
    Open,
    Back,
    /// The start page's switch for the gains saved.
    On(bool),
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, _view: &HearingView) {
    page.heading(&tr(OPEN_HEARING));
    let back = tr(BACK);
    page.footer(
        &[(back.as_str(), OcAction::Hearing(HearingAction::Back), true)],
        &[],
    );
}
