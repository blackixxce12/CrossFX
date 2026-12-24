//! The page of the headphone profiles' catalogue (design R-3).
//!
//! Its place in the window only: what it draws, what it needs to know ([`CatalogueView`]) and what its
//! controls ask for ([`CatalogueAction`]) are to come, and are this file's alone. Until the application
//! offers it (`crossfx-app`'s `output_calibration::catalogue`), nothing in the window leads here.

use super::{BACK, OPEN_CATALOGUE, OcAction, Page};
use crossfx_core::i18n::tr;

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CatalogueView {}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CatalogueAction {
    /// The way here from the profile page.
    Open,
    Back,
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, _view: &CatalogueView) {
    page.heading(&tr(OPEN_CATALOGUE));
    let back = tr(BACK);
    page.footer(
        &[(
            back.as_str(),
            OcAction::Catalogue(CatalogueAction::Back),
            true,
        )],
        &[],
    );
}
