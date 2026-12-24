//! The page of the subwoofer's alignment (design R-4).
//!
//! Its place in the window only: what it draws, what it needs to know ([`SubwooferView`]) and what its
//! controls ask for ([`SubwooferAction`]) are to come, and are this file's alone. Until the application
//! offers it (`crossfx-app`'s `output_calibration::subwoofer`), nothing in the window leads here.

use super::{BACK, OPEN_SUBWOOFER, OcAction, Page};
use crossfx_core::i18n::tr;

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubwooferView {}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SubwooferAction {
    /// The way here from the measurement page.
    Open,
    Back,
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, _view: &SubwooferView) {
    page.heading(&tr(OPEN_SUBWOOFER));
    let back = tr(BACK);
    page.footer(
        &[(
            back.as_str(),
            OcAction::Subwoofer(SubwooferAction::Back),
            true,
        )],
        &[],
    );
}
