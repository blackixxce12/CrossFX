//! The window's side of the headphone profiles' list (design R-3): what is searched, which model and
//! which of its profiles were chosen.
//!
//! The list itself, its file and its download are [`crate::catalogue`]'s; the app shows this page
//! what became of them ([`Wizard::set_catalogue`]) and carries out what it asks for
//! ([`Command::Headphones`]). A chosen profile goes the way one from a file goes: checked by
//! `ProfileDraft::new`, played as a preview on the profile's page, saved only by its Save.

use std::sync::Arc;
use std::time::Instant;

use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::opra;
use crossfx_ui::dialogs::output_calibration::catalogue::{
    BY, DOWNLOADING_LIST, FIRST_ONLY, INSTALL_CURL, LIST_DAMAGED, LIST_NOT_DELETED, LIST_NOT_SAVED,
    LIST_OF, MEASURED_BY, ModelView, NO_MATCH, NOT_DOWNLOADED, NOT_DOWNLOADED_SAVED_WORKS, OPRA,
    ProfileRow, READING_LIST, SAVED_UNREADABLE,
};
use crossfx_ui::dialogs::output_calibration::{CatalogueAction, CatalogueView, OcPage};

use super::{Command, Message, ProfileDraft, Wizard};
use crate::catalogue::{self, Ask, Busy, Problem};

/// The longest author, collection or detail drawn, in characters: what is saved may have been
/// written by hand.
const MOST_CHARS: usize = 160;

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// The list and what is being done with it, as the app last said.
    shelf: catalogue::State,
    query: String,
    found: opra::Found,
    /// The model chosen, by its place in the list.
    model: Option<usize>,
}

impl State {
    fn list(&self) -> Option<&opra::Catalogue> {
        self.shelf.list.as_ref().map(|list| &*list.catalogue)
    }

    fn model(&self) -> Option<&opra::Model> {
        self.list()?.model(self.model?)
    }

    fn search(&mut self) {
        let found = self.list().map(|list| list.search(&self.query));
        self.found = found.unwrap_or_default();
    }
}

impl Wizard {
    /// Whether the way to the page is shown: always. What it cannot do, it says there.
    pub(super) const fn catalogue_offered(&self) -> bool {
        true
    }

    /// What the page's controls, and the profile page's way to it, ask for.
    pub(super) fn catalogue_act(&mut self, action: CatalogueAction, _now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if action == CatalogueAction::OpenProject {
            // On the profile's page too, beside the profile's author.
            return vec![Command::OpenLink(catalogue::REPOSITORY)];
        }
        if action == CatalogueAction::Open {
            if self.page == OcPage::Profile && self.catalogue_offered() {
                if std::mem::take(&mut self.comparing) {
                    // Its button goes with the page: nothing would let it go.
                    commands.extend(self.profile_preview());
                }
                self.go(OcPage::Catalogue, &mut commands);
                self.catalogue.model = None;
                commands.push(Command::Headphones(Ask::Load));
            }
            return commands;
        }
        if self.page != OcPage::Catalogue {
            return commands;
        }
        self.message = None;
        match action {
            CatalogueAction::Open | CatalogueAction::OpenProject => {}
            CatalogueAction::Back => {
                if self.catalogue.model.take().is_none() {
                    self.go(OcPage::Profile, &mut commands);
                }
            }
            CatalogueAction::Download => commands.push(Command::Headphones(Ask::Download)),
            CatalogueAction::Delete => commands.push(Command::Headphones(Ask::Delete)),
            CatalogueAction::Search(query) => {
                query.as_str().clone_into(&mut self.catalogue.query);
                self.catalogue.search();
            }
            CatalogueAction::Choose(row) => {
                self.catalogue.model = self.catalogue.found.models.get(row).copied();
            }
            CatalogueAction::Pick(row) => commands.extend(self.pick_profile(row)),
        }
        commands
    }

    /// The profile in this place of the chosen model's: onto the profile's page with it, where it
    /// plays as a preview. One that cannot play leaves everything as it was, and says why.
    fn pick_profile(&mut self, row: usize) -> Vec<Command> {
        let Some((name, profile)) = self
            .catalogue
            .model()
            .and_then(|model| Some((model.full_name(), model.profiles.get(row)?.clone())))
        else {
            return Vec::new();
        };
        match ProfileDraft::new(name, profile.preamp_db, &profile.filters) {
            Ok(draft) => {
                let mut commands = Vec::new();
                self.go(OcPage::Profile, &mut commands);
                self.comparing = false;
                self.profile = Some(ProfileDraft {
                    by: profile.author,
                    source: OPRA.to_owned(),
                    ..draft
                });
                commands.extend(self.profile_preview());
                commands
            }
            Err(problem) => {
                self.message = Some(Message::Profile(problem));
                Vec::new()
            }
        }
    }

    /// The list, as the app has it now: a new one is searched again for what was typed.
    pub(crate) fn set_catalogue(&mut self, shelf: &catalogue::State) {
        let same = match (&self.catalogue.shelf.list, &shelf.list) {
            (None, None) => true,
            (Some(had), Some(has)) => Arc::ptr_eq(&had.catalogue, &has.catalogue),
            _ => false,
        };
        self.catalogue.shelf = shelf.clone();
        if !same {
            self.catalogue.model = None;
            self.catalogue.search();
        }
    }

    /// What went wrong with the list, for the page's message.
    pub(super) fn catalogue_message(&self) -> Option<String> {
        if self.page != OcPage::Catalogue || self.catalogue.shelf.busy.is_some() {
            return None;
        }
        let saved = self.catalogue.shelf.list.is_some();
        Some(match self.catalogue.shelf.problem? {
            Problem::NoCurl => tr(INSTALL_CURL),
            Problem::NotDownloaded if saved => tr(NOT_DOWNLOADED_SAVED_WORKS),
            Problem::NotDownloaded => tr(NOT_DOWNLOADED),
            Problem::Damaged => tr(LIST_DAMAGED),
            Problem::SavedUnreadable => tr(SAVED_UNREADABLE),
            Problem::NotSaved => tr(LIST_NOT_SAVED),
            Problem::NotDeleted => tr(LIST_NOT_DELETED),
        })
    }

    pub(super) fn catalogue_view(&self) -> CatalogueView {
        let State {
            shelf,
            query,
            found,
            ..
        } = &self.catalogue;
        let list = self.catalogue.list();
        let note = if list.is_none() || !query.chars().any(char::is_alphanumeric) {
            None
        } else if found.models.is_empty() {
            Some(tr(NO_MATCH))
        } else if found.more {
            Some(tr_args(FIRST_ONLY, &[&opra::MOST_FOUND.to_string()]))
        } else {
            None
        };
        CatalogueView {
            list: list.is_some(),
            busy: shelf.busy.map(|busy| match busy {
                Busy::Reading => tr(READING_LIST),
                Busy::Downloading => tr(DOWNLOADING_LIST),
            }),
            dated: (shelf.list.as_ref())
                .and_then(catalogue::List::date)
                .map(|date| tr_args(LIST_OF, &[&date])),
            query: query.clone(),
            found: (found.models.iter())
                .filter_map(|index| Some(list?.model(*index)?.full_name()))
                .collect(),
            note,
            model: self.catalogue.model().map(|model| ModelView {
                name: model.full_name(),
                profiles: (model.profiles.iter())
                    .map(|profile| ProfileRow {
                        by: by_line(&profile.author).unwrap_or_default(),
                        details: details_line(&profile.details),
                    })
                    .collect(),
            }),
        }
    }
}

/// "By …", for a profile whose author is known.
pub(super) fn by_line(author: &str) -> Option<String> {
    let author = opra::clean(author, MOST_CHARS);
    (!author.is_empty()).then(|| tr_args(BY, &[&author]))
}

/// What else the list says of a profile. The project writes who measured the headphones in English
/// ("Measured by … • target"): that part is said in the interface's language, the rest as it is.
fn details_line(details: &str) -> String {
    let parts: Vec<String> = details
        .split('•')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| match part.strip_prefix("Measured by ") {
            Some(who) => tr_args(MEASURED_BY, &[who]),
            None => part.to_owned(),
        })
        .collect();
    parts.join(" • ")
}

#[cfg(test)]
mod tests;
