use super::*;
use crate::dialogs::settings::{NavIcons, SettingsDialog, SettingsState, WINDOW_SIZE};
use crossfx_core::cable_names::Named;
use crossfx_core::{DeviceDirection, Platform, Settings, ThemeMode};
use egui::{Event, PointerButton, Pos2};

fn side(now: &str, before: &str, users: bool) -> Named {
    Named {
        id: now.to_owned(),
        name: now.to_owned(),
        adapter: String::new(),
        direction: DeviceDirection::Input,
        now: now.to_owned(),
        before: before.to_owned(),
        users,
    }
}

fn frame(
    ctx: &egui::Context,
    state: &SettingsState,
    events: Vec<Event>,
) -> (Vec<SettingsAction>, Vec<(String, Rect)>) {
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
    let input = egui::RawInput {
        screen_rect: Some(outer),
        events,
        ..Default::default()
    };
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        let shown = SettingsDialog::new(state).show(
            ui,
            outer,
            Palette::new(ThemeMode::Dark),
            &mut AssetCache::new(),
            &mut NavIcons::new(),
        );
        actions.extend(shown.actions);
    });
    let texts = crate::views::testing::texts(&std::mem::take(&mut output.shapes))
        .into_iter()
        .map(|(text, rect, _)| (text, rect))
        .collect();
    output.drop_without_applying_deltas();
    (actions, texts)
}

/// What clicking the topmost text `label` asks for.
fn click(state: &SettingsState, label: &str) -> Vec<SettingsAction> {
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .drop_without_applying_deltas();
    let (_, texts) = frame(&ctx, state, Vec::new());
    let pos = texts
        .iter()
        .rfind(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("{label} in {texts:?}"))
        .1
        .center();
    let press = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    [
        vec![Event::PointerMoved(pos)],
        vec![press(true)],
        vec![press(false)],
    ]
    .into_iter()
    .flat_map(|events| frame(&ctx, state, events).0)
    .collect()
}

fn on_windows(pane: CableNamesPane) -> SettingsState {
    let mut state = SettingsState::new(Settings::default());
    state.platform = Platform::WINDOWS;
    state.cable_names = pane;
    state
}

fn named() -> CableNamesPane {
    CableNamesPane {
        wish: Wish {
            names: true,
            bare: false,
        },
        names: CableNames {
            sides: vec![side("CrossFX Input", "CABLE Output", false)],
            microphone: Some("CrossFX Input".to_owned()),
            ..CableNames::default()
        },
        ..CableNamesPane::default()
    }
}

#[test]
fn the_button_is_there_only_with_a_cable_of_crossfx_s() {
    let ctx = egui::Context::default();
    let (_, texts) = frame(&ctx, &on_windows(CableNamesPane::default()), Vec::new());
    assert!(texts.iter().all(|(text, _)| text != "Cable names…"));
    assert_eq!(
        click(&on_windows(named()), "Cable names…"),
        [SettingsAction::ShowCableNames]
    );
}

#[test]
fn the_switches_ask_for_what_they_say_and_the_second_needs_the_first() {
    let mut state = on_windows(named());
    state.cable_names_open = true;
    assert_eq!(
        click(&state, NAMES_SWITCH),
        [SettingsAction::SetCableNames(Wish::default())]
    );
    assert_eq!(
        click(&state, BARE_SWITCH),
        [SettingsAction::SetCableNames(Wish {
            names: true,
            bare: true
        })]
    );
    state.cable_names.wish.names = false;
    assert_eq!(click(&state, BARE_SWITCH), []);
    state.cable_names.busy = true;
    assert_eq!(click(&state, NAMES_SWITCH), []);
}

#[test]
fn an_administrator_is_offered_only_where_windows_asks_for_one() {
    let mut state = on_windows(named());
    state.cable_names_open = true;
    state.cable_names.names.refused = Some(Refusal::AccessDenied);
    assert_eq!(
        click(&state, AS_ADMINISTRATOR),
        [SettingsAction::ChangeCableNamesAsAdministrator]
    );
    let ctx = egui::Context::default();
    state.cable_names.names.refused = Some(Refusal::NotTaken);
    let (_, texts) = frame(&ctx, &state, Vec::new());
    assert!(texts.iter().all(|(text, _)| text != AS_ADMINISTRATOR));
    assert_eq!(
        state.cable_names.refusal().as_deref(),
        Some("Windows did not take this change.")
    );
    state.cable_names.names.refused = Some(Refusal::NoJournal("disk full".to_owned()));
    assert_eq!(
        state.cable_names.refusal().as_deref(),
        Some("This change is not made: CrossFX could not write down the old name (disk full).")
    );
}

#[test]
fn the_dialog_says_to_choose_a_device_again_in_programs_that_go_by_the_name() {
    let mut state = on_windows(named());
    state.cable_names_open = true;
    let (_, texts) = frame(&egui::Context::default(), &state, Vec::new());
    for note in [NAMES_NOTE, BY_NAME_NOTE, BARE_NOTE] {
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.split_whitespace().eq(note.split_whitespace())),
            "{note} in {texts:?}"
        );
    }
}

#[test]
fn each_device_is_said_with_the_name_it_had() {
    let pane = CableNamesPane {
        names: CableNames {
            sides: vec![
                side("CrossFX Input", "CABLE Output", false),
                side("CABLE Input", "CABLE Input", false),
                side("Games", "Games", true),
            ],
            ..CableNames::default()
        },
        ..CableNamesPane::default()
    };
    assert_eq!(
        pane.devices(),
        [
            "CrossFX Input, before: CABLE Output",
            "CABLE Input",
            "Games: your own name, which CrossFX leaves as it is",
        ]
    );
    assert_eq!(CableNamesPane::default().devices(), [NO_CABLE_NOW]);
}
