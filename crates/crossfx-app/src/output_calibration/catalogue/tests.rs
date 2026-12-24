use super::*;
use crate::catalogue::List;
use crate::catalogue::tests::made_up;
use crossfx_core::calibration::{Compare, Layout, OutputCalibration, Position};
use crossfx_ui::dialogs::output_calibration::{LOWERS_TOO_MUCH, OcAction, Query};

use crate::output_calibration::Context;

const DEVICE: &str = "headphones";

fn act(action: CatalogueAction) -> OcAction {
    OcAction::Catalogue(action)
}

fn search(text: &str) -> OcAction {
    act(CatalogueAction::Search(Query::new(text)))
}

/// The profile's page of a device with `table` saved.
fn on_profile_page(table: Vec<OutputCalibration>) -> (Wizard, Instant) {
    let now = Instant::now();
    let layout = Layout::new(&[Some(Position::FrontLeft), Some(Position::FrontRight)]);
    let context = Context {
        table,
        name: "Headphones (USB)".to_owned(),
        ..Context::default()
    };
    let mut wizard = Wizard::open(DEVICE, "", layout, context, now);
    wizard.act(OcAction::OpenProfile, now);
    (wizard, now)
}

fn list(brand: &str) -> catalogue::State {
    let read = opra::Catalogue::read(&made_up(brand, 1000)).expect("a list");
    catalogue::State {
        list: Some(List::of(read, 1_800_000_000)),
        ..catalogue::State::default()
    }
}

/// The list's page, with `brand`'s list on it.
fn on_the_page(table: Vec<OutputCalibration>, brand: &str) -> (Wizard, Instant) {
    let (mut wizard, now) = on_profile_page(table);
    wizard.act(act(CatalogueAction::Open), now);
    wizard.set_catalogue(&list(brand));
    (wizard, now)
}

fn view(wizard: &Wizard) -> CatalogueView {
    wizard.view().catalogue_page.expect("the list's page")
}

fn previewed(commands: &[Command]) -> Option<&OutputCalibration> {
    commands.iter().find_map(|command| match command {
        Command::Preview(Some(entry)) => Some(entry),
        _ => None,
    })
}

#[test]
fn opening_the_page_reads_what_is_kept_and_only_its_button_downloads() {
    let (mut wizard, now) = on_profile_page(Vec::new());
    assert!(wizard.view().offers.catalogue);
    let commands = wizard.act(act(CatalogueAction::Open), now);
    assert_eq!(commands, [Command::Headphones(Ask::Load)]);
    assert_eq!(wizard.page(), OcPage::Catalogue);
    assert_eq!(view(&wizard), CatalogueView::default());
    for action in [
        search("model"),
        act(CatalogueAction::Choose(0)),
        act(CatalogueAction::Pick(0)),
        act(CatalogueAction::Open),
    ] {
        assert!(wizard.act(action, now).is_empty(), "{action:?}");
    }
    let commands = wizard.act(act(CatalogueAction::Download), now);
    assert_eq!(commands, [Command::Headphones(Ask::Download)]);
    let commands = wizard.act(act(CatalogueAction::Delete), now);
    assert_eq!(commands, [Command::Headphones(Ask::Delete)]);
    // The project's page is the program's own address.
    let commands = wizard.act(act(CatalogueAction::OpenProject), now);
    assert_eq!(
        commands,
        [Command::OpenLink("https://github.com/opra-project/OPRA")]
    );
    // Back changes nothing that plays.
    assert!(wizard.act(act(CatalogueAction::Back), now).is_empty());
    assert_eq!(wizard.page(), OcPage::Profile);
    // Off the page, its buttons are not there to be pressed.
    for action in [CatalogueAction::Download, CatalogueAction::Delete] {
        assert!(wizard.act(act(action), now).is_empty());
    }
}

#[test]
fn a_model_found_by_name_gives_its_profile_to_the_profiles_page_as_a_preview() {
    let (mut wizard, now) = on_the_page(Vec::new(), "Acme");
    let shown = view(&wizard);
    assert!(shown.list && shown.found.is_empty() && shown.note.is_none());
    assert!(
        shown
            .dated
            .is_some_and(|dated| dated.starts_with("List of 2027-01-1"))
    );
    // What is typed is searched at once.
    wizard.act(search("acme"), now);
    let shown = view(&wizard);
    assert_eq!(shown.found.len(), opra::MOST_FOUND);
    assert_eq!(
        shown.note.as_deref(),
        Some("Only the first 50 are shown. Type more of the name.")
    );
    wizard.act(search("no such"), now);
    assert_eq!(view(&wizard).note.as_deref(), Some(NO_MATCH));
    wizard.act(search("model0007"), now);
    assert_eq!(view(&wizard).found, ["Acme Model 0007"]);
    assert_eq!(view(&wizard).note, None);
    // A row that is not there.
    wizard.act(act(CatalogueAction::Choose(5)), now);
    assert!(view(&wizard).model.is_none());
    wizard.act(act(CatalogueAction::Choose(0)), now);
    let model = view(&wizard).model.expect("the model");
    assert_eq!(model.name, "Acme Model 0007");
    assert_eq!(model.profiles.len(), 1);
    assert_eq!(model.profiles[0].by, "By Somebody");
    assert_eq!(
        model.profiles[0].details,
        "Measured by Someone Else • Made-up target"
    );
    assert!(wizard.act(act(CatalogueAction::Pick(9)), now).is_empty());

    let commands = wizard.act(act(CatalogueAction::Pick(0)), now);
    let entry = previewed(&commands).expect("it plays at once").clone();
    assert!(entry.profile_on);
    assert_eq!(entry.profile, "Acme Model 0007");
    assert_eq!(entry.filters, ["LSC 100 4 0.7", "PK 3000 -2.5 1.5"]);
    assert_eq!(entry.preamp_db, -4.0);
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::Save(_))),
        "nothing is saved before Save"
    );
    assert_eq!(wizard.page(), OcPage::Profile);
    let page = wizard.view().profile_page.expect("the profile's page");
    assert_eq!(page.by.as_deref(), Some("By Somebody"));
    assert!(page.from_opra && page.changed && !page.saved);

    let commands = wizard.act(OcAction::SaveProfile, now);
    let saved = commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("saved");
    assert_eq!(saved.profile_by, "Somebody");
    assert_eq!(saved.profile_source, "OPRA");
    // Opened again, it says the same, and is the saved one.
    let (wizard, _) = on_profile_page(vec![saved]);
    let page = wizard.view().profile_page.expect("the profile's page");
    assert_eq!(page.by.as_deref(), Some("By Somebody"));
    assert!(page.from_opra && page.saved && !page.changed);
}

#[test]
fn a_file_after_a_profile_from_the_list_names_nobody() {
    let (mut wizard, now) = on_the_page(Vec::new(), "Acme");
    wizard.act(search("0007"), now);
    wizard.act(act(CatalogueAction::Choose(0)), now);
    wizard.act(act(CatalogueAction::Pick(0)), now);
    wizard.act(OcAction::SaveProfile, now);
    wizard.act(OcAction::OpenProfile, now);
    let commands = wizard.import(
        Some("Mine ParametricEQ.txt"),
        Some(b"Preamp: -3 dB\nFilter 1: ON PK Fc 1000 Hz Gain -2 dB Q 1\n"),
    );
    let entry = previewed(&commands).expect("the file plays");
    assert_eq!(entry.profile, "Mine");
    assert!(entry.profile_by.is_empty() && entry.profile_source.is_empty());
    let page = wizard.view().profile_page.expect("the profile's page");
    assert!(page.by.is_none() && !page.from_opra);
    // Removed, nothing of the author stays behind.
    let commands = wizard.act(OcAction::RemoveProfile, now);
    assert!(commands.contains(&Command::Remove(DEVICE.to_owned(), String::new())));
}

#[test]
fn a_profile_that_would_lower_the_sound_too_much_says_so_and_changes_nothing() {
    let (mut wizard, now) = on_the_page(Vec::new(), "Acme");
    wizard.act(search("model 0000"), now);
    wizard.act(act(CatalogueAction::Choose(0)), now);
    let rows = view(&wizard).model.expect("the model").profiles;
    assert_eq!(rows[1].by, "By Too Loud");
    assert!(wizard.act(act(CatalogueAction::Pick(1)), now).is_empty());
    assert_eq!(wizard.page(), OcPage::Catalogue);
    assert_eq!(wizard.view().message.as_deref(), Some(LOWERS_TOO_MUCH));
    // The way back is a stage at a time, and what was typed stays.
    wizard.act(act(CatalogueAction::Back), now);
    assert_eq!(wizard.view().message, None);
    assert_eq!(view(&wizard).found, ["Acme Model 0000"]);
    wizard.act(act(CatalogueAction::Back), now);
    assert_eq!(wizard.page(), OcPage::Profile);
}

#[test]
fn a_new_list_is_searched_again_and_the_same_one_with_a_new_date_keeps_the_place() {
    let (mut wizard, now) = on_the_page(Vec::new(), "Acme");
    wizard.act(search("0007"), now);
    wizard.act(act(CatalogueAction::Choose(0)), now);
    let mut same = wizard.catalogue.shelf.clone();
    same.busy = Some(Busy::Downloading);
    wizard.set_catalogue(&same);
    assert_eq!(view(&wizard).busy.as_deref(), Some(DOWNLOADING_LIST));
    assert!(view(&wizard).model.is_some());
    wizard.set_catalogue(&list("Newer"));
    let shown = view(&wizard);
    assert!(
        shown.model.is_none(),
        "its place in the old list is no place"
    );
    assert_eq!(shown.found, ["Newer Model 0007"]);
    // Deleted: nothing to choose from, and nothing left over.
    wizard.set_catalogue(&catalogue::State::default());
    let shown = view(&wizard);
    assert!(!shown.list && shown.found.is_empty() && shown.note.is_none());
}

#[test]
fn what_went_wrong_is_said_on_this_page_alone_and_not_while_it_is_tried_again() {
    let (mut wizard, now) = on_the_page(Vec::new(), "Acme");
    let with = |problem, saved: bool| catalogue::State {
        problem: Some(problem),
        list: list("Acme").list.filter(|_| saved),
        ..catalogue::State::default()
    };
    for (problem, saved, said) in [
        (Problem::NoCurl, false, INSTALL_CURL),
        (Problem::NotDownloaded, false, NOT_DOWNLOADED),
        (Problem::NotDownloaded, true, NOT_DOWNLOADED_SAVED_WORKS),
        (Problem::Damaged, true, LIST_DAMAGED),
        (Problem::SavedUnreadable, false, SAVED_UNREADABLE),
        (Problem::NotSaved, true, LIST_NOT_SAVED),
        (Problem::NotDeleted, true, LIST_NOT_DELETED),
    ] {
        let mut state = with(problem, saved);
        wizard.set_catalogue(&state);
        assert_eq!(wizard.view().message.as_deref(), Some(said));
        state.busy = Some(Busy::Downloading);
        wizard.set_catalogue(&state);
        assert_eq!(wizard.view().message, None, "{problem:?}");
    }
    wizard.set_catalogue(&with(Problem::NotDeleted, true));
    wizard.act(act(CatalogueAction::Back), now);
    assert_eq!(wizard.view().message, None);
}

#[test]
fn a_comparison_that_is_held_ends_with_the_page_it_is_on() {
    let mut saved = OutputCalibration::new(DEVICE, "");
    saved.profile_on = true;
    saved.filters = vec!["PK 1000 -2 1".to_owned()];
    let (mut wizard, now) = on_profile_page(vec![saved]);
    let commands = wizard.act(OcAction::Compare(true), now);
    assert!(matches!(
        commands[..],
        [Command::Compared(_, Compare { profile: true, .. })]
    ));
    let commands = wizard.act(act(CatalogueAction::Open), now);
    assert!(previewed(&commands).is_some_and(|entry| entry.profile_on));
}

#[test]
fn what_a_settings_file_says_of_an_author_is_drawn_as_one_clean_line() {
    assert_eq!(by_line(""), None);
    assert_eq!(by_line("\u{202E}\n"), None);
    assert_eq!(by_line("A\u{1B}\nB"), Some("By A B".to_owned()));
    let long = by_line(&"x".repeat(10_000)).expect("a line");
    assert!(long.chars().count() < 200);
    assert_eq!(details_line(""), "");
    assert_eq!(details_line(" • Target •• "), "Target");
}
