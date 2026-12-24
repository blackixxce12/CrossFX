//! The window's side of the headphone profiles' catalogue (design R-3).
//!
//! The page is not made yet: its place in the wizard is here, and is this file's alone. Nothing
//! leads to it until [`Wizard::catalogue_offered`] says so.

use std::time::Instant;

use crossfx_ui::dialogs::output_calibration::{CatalogueAction, CatalogueView, OcPage};

use super::{Command, Wizard};

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {}

impl Wizard {
    /// Whether the way to the page is shown. Not before the page does what it says: true when it
    /// does, and then only where it applies.
    pub(super) const fn catalogue_offered(&self) -> bool {
        false
    }

    /// What the page's controls, and the profile page's way to it, ask for.
    pub(super) fn catalogue_act(&mut self, action: CatalogueAction, _now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            CatalogueAction::Open => {
                if self.page == OcPage::Profile && self.catalogue_offered() {
                    self.catalogue = State::default();
                    self.go(OcPage::Catalogue, &mut commands);
                }
            }
            CatalogueAction::Back => {
                if self.page == OcPage::Catalogue {
                    self.go(OcPage::Profile, &mut commands);
                }
            }
        }
        commands
    }

    pub(super) fn catalogue_view(&self) -> CatalogueView {
        let State {} = &self.catalogue;
        CatalogueView {}
    }
}
