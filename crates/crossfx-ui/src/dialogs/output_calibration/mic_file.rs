//! The page of the measured microphone's file (design R-2).
//!
//! Its place in the window only: what it draws, what it needs to know ([`MicFileView`]) and what its
//! controls ask for ([`MicFileAction`]) are to come, and are this file's alone. Until the application
//! offers it (`crossfx-app`'s `output_calibration::mic_file`), nothing in the window leads here.

use super::{BACK, OPEN_MIC_FILE, OcAction, Page};
use crossfx_core::i18n::tr;

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MicFileView {}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MicFileAction {
    /// The way here from the measurement page.
    Open,
    Back,
    /// The start page's switch for the full-range response saved.
    ResponseOn(bool),
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, _view: &MicFileView) {
    page.heading(&tr(OPEN_MIC_FILE));
    let back = tr(BACK);
    page.footer(
        &[(back.as_str(), OcAction::MicFile(MicFileAction::Back), true)],
        &[],
    );
}
