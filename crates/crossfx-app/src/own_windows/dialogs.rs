//! The dialogs in windows of their own (design of 1.3.1, Ч2 to Ч4): who is over whom, what closes them and what that stops, and what the main window is
//! meanwhile, and how they come back with it. What is the same for every window is in [`super::tests`].

use super::tests::{draw_twice, key, shell, wheel};
use super::*;
use crate::test_windows::Windows;
use crate::{Confirm, Runtime};
use crossfx_app::audio_link::FakeEngine;
use crossfx_core::calibration::{Layout, Playing, Position};
use crossfx_core::messages::{AudioToUi, Meters, UiToAudio};
use crossfx_core::{AudioStatus, DeviceDirection, ViewMode};
use crossfx_ui::dialogs::output_calibration::{Listener, OcAction, OcPage};
use crossfx_ui::dialogs::{
    CalibrationPhase, CalibrationView, SettingsTab, changelog, message, output_calibration,
    presets, settings,
};
use egui::{Event, Key, Pos2, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ROOT: ViewportId = ViewportId::ROOT;
const DEVICE: &str = "{0.0.0.00000000}.{speakers}";
const PROFILE: &str = "Preamp: -4.2 dB\nFilter 1: ON PK Fc 300 Hz Gain -2.0 dB Q 0.90\n";

/// Run `test` on a shell with a microphone and an output that can be calibrated.
fn with_devices(test: impl FnOnce(&mut Shell<'_>, &Windows, &FakeEngine)) {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut rt, engine) = runtime(dir.path());
    let windows = Windows::new(crossfx_ui::window_size(rt.app.state.view));
    let mut shell = shell(&mut rt, &windows);
    windows.frame(&mut shell);
    test(&mut shell, &windows, &engine);
}

fn runtime(dir: &std::path::Path) -> (Runtime, FakeEngine) {
    let (rt, engine) = crate::calibration_tests::runtime_and_engine(dir, true);
    let stereo = [Some(Position::FrontLeft), Some(Position::FrontRight)];
    let calibration = Playing {
        layout: Layout::new(&stereo),
        ..AudioStatus::default().calibration
    };
    engine.feed(AudioToUi::Status {
        direction: DeviceDirection::Output,
        status: AudioStatus {
            calibration,
            processing: true,
            ..AudioStatus::default()
        },
    });
    engine.feed(AudioToUi::CalibrationPlace(Some((
        DEVICE.to_owned(),
        String::new(),
    ))));
    (rt, engine)
}

/// Open `pane` as what opens it does.
fn open(shell: &mut Shell<'_>, pane: Pane) {
    match pane {
        Pane::Under => unreachable!("the other tests' own"),
        Pane::Settings => shell.open_settings(),
        Pane::Changelog => shell.changelog = true,
        Pane::Calibration => shell.open_calibration(),
        Pane::OutputCalibration => shell.open_output_calibration(),
        Pane::Import => shell.open_import(),
        Pane::ImportBox => {
            let import = shell.import.as_mut().expect("under it");
            import.notice = Some(presets::NO_PRESETS_FOUND.to_owned());
        }
        Pane::Export => shell.open_export(),
        // The export itself would end with its folder open on the screen.
        Pane::ExportBox => {
            let export = shell.export.as_mut().expect("under it");
            export.collisions = vec!["One".to_owned(), "Two".to_owned()];
        }
        Pane::Question => shell.confirm = Some(Confirm::ResetPresets),
    }
    assert!(shell.is_open(pane), "{pane:?}");
}

/// Open `pane` and have its window come up with the focus, as Windows gives it.
fn bring_up(shell: &mut Shell<'_>, windows: &Windows, pane: Pane) -> ViewportId {
    open(shell, pane);
    windows.frame(shell);
    let id = own(shell, pane);
    windows.focus(Some(id));
    windows.frame(shell);
    id
}

fn own(shell: &Shell<'_>, pane: Pane) -> ViewportId {
    let window = shell.windows.window(pane);
    window.unwrap_or_else(|| panic!("{pane:?} has a window"))
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Move to `at` in `id` and press, a frame for each; the button stays down.
fn press(shell: &mut Shell<'_>, windows: &Windows, id: ViewportId, at: Pos2) {
    for event in [
        Event::PointerMoved(at),
        Event::PointerMoved(at),
        button(at, true),
    ] {
        windows.give(id, [event]);
        windows.frame(shell);
    }
}

/// The texts `id` painted last, and where.
fn texts(windows: &Windows, id: ViewportId) -> Vec<(String, egui::Rect)> {
    let shapes = windows.window(id).expect("there").shapes;
    let texts = shapes.iter().filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => Some((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        _ => None,
    });
    texts.collect()
}

/// The middle of `text` in `id`.
fn text(windows: &Windows, id: ViewportId, text: &str) -> Pos2 {
    let mut texts = texts(windows, id).into_iter();
    let found = texts.find(|(shown, _)| shown == text);
    found
        .unwrap_or_else(|| panic!("{text:?} is shown"))
        .1
        .center()
}

/// The middle of the ✕ of a dialog of `size`.
fn cross(size: Vec2) -> Pos2 {
    let outer = egui::Rect::from_min_size(Pos2::ZERO, size);
    crossfx_ui::dialogs::close_button_rect(crossfx_ui::dialogs::title_bar_rect(outer)).center()
}

fn size(windows: &Windows, id: ViewportId) -> Vec2 {
    windows.window(id).expect("there").pixels
}

/// Whether the engine was told of `wanted` since it was last asked.
fn told(engine: &FakeEngine, wanted: impl Fn(&UiToAudio) -> bool) -> bool {
    engine.take_sent().iter().any(wanted)
}

/// Those that open with nothing under them.
const ALONE: [Pane; 6] = [
    Pane::Settings,
    Pane::Changelog,
    Pane::Calibration,
    Pane::OutputCalibration,
    Pane::Import,
    Pane::Export,
];

#[test]
fn each_dialog_has_a_window_of_its_size_and_the_main_one_neither_grows_nor_darkens() {
    for pane in ALONE {
        with_devices(|shell, windows, _| {
            shell.rt.app.state.view = ViewMode::Lite;
            for _ in 0..3 {
                windows.frame(shell);
            }
            let main = crossfx_ui::window_size(ViewMode::Lite);
            assert_eq!(size(windows, ROOT), main);
            let painted = || windows.window(ROOT).expect("there").shapes.len();
            let before = painted();
            windows.take_commands(ROOT);
            let id = bring_up(shell, windows, pane);
            windows.frame(shell);
            let wanted = match pane {
                Pane::Settings => settings::WINDOW_SIZE,
                Pane::Changelog => changelog::WINDOW_SIZE,
                Pane::Calibration => vec2(410.0, 277.0),
                Pane::Import => presets::import::WINDOW_SIZE,
                Pane::Export => presets::export::WINDOW_SIZE,
                _ => output_calibration::layout::WINDOW_SIZE,
            };
            assert_eq!(size(windows, id), wanted, "{pane:?}");
            assert_eq!(size(windows, ROOT), main, "{pane:?}");
            assert_eq!(painted(), before, "{pane:?}: no backdrop, no dialog");
            let resized = |command: &ViewportCommand| {
                matches!(
                    command,
                    ViewportCommand::InnerSize(_)
                        | ViewportCommand::MinInnerSize(_)
                        | ViewportCommand::MaxInnerSize(_)
                )
            };
            assert!(!windows.take_commands(ROOT).iter().any(resized), "{pane:?}");
            let files = windows.window(id).expect("there").builder.drag_and_drop;
            assert_eq!(files, Some(pane == Pane::OutputCalibration));
            assert_eq!(windows.created(), [id]);
        });
    }
}

#[test]
fn what_settings_open_stands_over_them_and_its_escape_leaves_them_open() {
    for twice in [false, true] {
        for pane in [
            Pane::Changelog,
            Pane::Calibration,
            Pane::OutputCalibration,
            Pane::Question,
        ] {
            with_devices(|shell, windows, _| {
                if twice {
                    draw_twice(windows, true);
                }
                let settings = bring_up(shell, windows, Pane::Settings);
                for from in 0..3 {
                    let over = bring_up(shell, windows, pane);
                    let owner = |id| windows.window(id).expect("there").owner;
                    assert_eq!(owner(over), Some(settings), "{pane:?}");
                    assert_eq!(owner(settings), Some(ROOT), "{pane:?}");
                    // Under it Settings answer nothing: neither the ✕ nor Alt+F4.
                    windows.click(shell, settings, cross(settings::WINDOW_SIZE));
                    windows.close(settings);
                    windows.frame(shell);
                    assert!(shell.settings.is_some() && shell.is_open(pane), "{pane:?}");
                    windows.give([over, settings, ROOT][from], [key(Key::Escape)]);
                    // One pressed in a window under it may take a frame to come to it.
                    windows.frame(shell);
                    windows.frame(shell);
                    assert!(!shell.is_open(pane), "{pane:?}, {from}");
                    assert!(shell.settings.is_some(), "{pane:?}, {from}");
                    windows.frame(shell);
                    assert_eq!(windows.children(), [settings], "{pane:?}");
                }
                windows.give(settings, [key(Key::Escape)]);
                windows.frame(shell);
                assert!(shell.settings.is_none(), "their own again");
                windows.frame(shell);
                assert!(windows.children().is_empty());
            });
        }
    }
}

/// Over the wizard: an effect's or the driver's question that comes by itself.
#[test]
fn a_question_over_a_wizard_over_settings_is_answered_alone() {
    for wizard in [Pane::Calibration, Pane::OutputCalibration] {
        with_devices(|shell, windows, _| {
            let settings = bring_up(shell, windows, Pane::Settings);
            let under = bring_up(shell, windows, wizard);
            let over = bring_up(shell, windows, Pane::Question);
            let owner = |id| windows.window(id).expect("there").owner;
            assert_eq!(owner(over), Some(under));
            assert_eq!(owner(under), Some(settings));
            assert_eq!(shell.windows.top(), Some(over));
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            windows.frame(shell);
            assert!(shell.confirm.is_none());
            assert!(shell.is_open(wizard) && shell.settings.is_some());
            windows.frame(shell);
            assert_eq!(windows.children(), [settings, under]);
        });
    }
}

/// The tray's Settings while a question is asked.
#[test]
fn settings_that_come_later_stand_under_the_question_that_is_there() {
    with_devices(|shell, windows, _| {
        let over = bring_up(shell, windows, Pane::Question);
        open(shell, Pane::Settings);
        windows.frame(shell);
        let settings = own(shell, Pane::Settings);
        let window = |id| windows.window(id).expect("there");
        assert_eq!(window(over).owner, Some(settings));
        assert_eq!(window(settings).owner, Some(ROOT));
        assert_eq!(shell.windows.top(), Some(over));
        assert_eq!(
            window(settings).builder.active,
            Some(false),
            "the focus stays"
        );
        assert!(window(settings).visible && window(over).focused);
        // A click on them brings the keys back to the question.
        windows.focus(Some(settings));
        windows.frame(shell);
        windows.frame(shell);
        assert!(window(over).focused);
        windows.give(over, [key(Key::Escape)]);
        windows.frame(shell);
        assert!(shell.confirm.is_none() && shell.settings.is_some());
        windows.frame(shell);
        assert_eq!(windows.children(), [settings]);
    });
}

/// Settings can be moved away from the main window, and to another display.
#[test]
fn each_window_comes_up_over_the_one_under_it_and_on_its_display() {
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, false);
            }
            let settings = bring_up(shell, windows, Pane::Settings);
            let placed = |id| windows.window(id).expect("there").placed_over;
            assert_eq!(placed(settings), Some(ROOT));
            windows.set_scale(settings, 1.5);
            windows.frame(shell);
            // eframe makes it at the main window's scale, and it goes to Settings'.
            open(shell, Pane::Calibration);
            windows.frame(shell);
            let wizard = own(shell, Pane::Calibration);
            assert_eq!(placed(wizard), Some(settings));
            let window = || windows.window(wizard).expect("there");
            assert!(!window().visible, "not of its size yet");
            windows.frame(shell);
            assert!(window().visible);
            assert_eq!(window().pixels, (vec2(410.0, 277.0) * 1.5).round());
        });
    }
}

/// None of them is where it is to be when the next is put in its place.
#[cfg(windows)]
#[test]
fn windows_that_come_up_together_all_do_over_the_main_one() {
    with_devices(|shell, windows, _| {
        windows.minimise(ROOT, true);
        windows.frame(shell);
        open(shell, Pane::Settings);
        open(shell, Pane::Question);
        windows.frame(shell);
        windows.minimise(ROOT, false);
        windows.frame(shell);
        windows.frame(shell);
        for pane in [Pane::Settings, Pane::Question] {
            let window = windows.window(own(shell, pane)).expect("there");
            assert_eq!(window.placed_over, Some(ROOT), "{pane:?}");
        }
    });
}

/// Import and Export Presets, and the message box each may have over it.
const FILES: [(Pane, Pane); 2] = [
    (Pane::Import, Pane::ImportBox),
    (Pane::Export, Pane::ExportBox),
];

#[test]
fn each_way_out_of_import_and_of_export_closes_it() {
    for twice in [false, true] {
        for (pane, _) in FILES {
            for way in ["✕", "Escape", "Escape in the main window", "Alt+F4"] {
                with_devices(|shell, windows, _| {
                    if twice {
                        draw_twice(windows, true);
                    }
                    let id = bring_up(shell, windows, pane);
                    for _ in 0..5 {
                        windows.frame(shell);
                    }
                    match way {
                        "✕" => windows.click(shell, id, cross(size(windows, id))),
                        "Escape" => windows.give(id, [key(Key::Escape)]),
                        "Alt+F4" => windows.close(id),
                        _ => windows.give(ROOT, [key(Key::Escape)]),
                    }
                    if shell.is_open(pane) {
                        windows.frame(shell);
                    }
                    assert!(!shell.is_open(pane), "{pane:?}: {way}");
                    if windows.window(id).is_some() {
                        assert_eq!(windows.next_frame(), Duration::ZERO, "{pane:?}: {way}");
                        windows.frame(shell);
                    }
                    assert!(windows.children().is_empty(), "{pane:?}: {way}");
                    assert!(!shell.pane_open(), "the menu opens again");
                });
            }
        }
    }
}

/// The box is wider than Import itself, which a pane inside it would have cut.
#[test]
fn a_box_over_import_or_export_has_a_window_over_theirs_and_is_answered_once() {
    for twice in [false, true] {
        for (pane, over) in FILES {
            for way in ["a button", "✕", "Escape", "Escape under it", "Alt+F4"] {
                with_devices(|shell, windows, _| {
                    if twice {
                        draw_twice(windows, true);
                    }
                    let under = bring_up(shell, windows, pane);
                    let id = bring_up(shell, windows, over);
                    let window = |id| windows.window(id).expect("there");
                    assert_eq!(window(id).owner, Some(under));
                    assert_eq!(window(id).pixels, message::WINDOW_SIZE);
                    for _ in 0..5 {
                        windows.frame(shell);
                    }
                    for (shown, _) in texts(windows, under) {
                        assert!(
                            !["OK", "Yes"].contains(&&*shown),
                            "it is not drawn there too"
                        );
                    }
                    // Under it the dialog answers nothing.
                    windows.close(under);
                    windows.frame(shell);
                    windows.click(shell, under, cross(size(windows, under)));
                    assert!(shell.is_open(over) && shell.is_open(pane), "{pane:?}");
                    match way {
                        "a button" => {
                            let button = if pane == Pane::Import { "OK" } else { "No" };
                            windows.click(shell, id, text(windows, id, button));
                        }
                        "✕" => windows.click(shell, id, cross(message::WINDOW_SIZE)),
                        "Escape" => windows.give(id, [key(Key::Escape)]),
                        "Escape under it" => windows.give(under, [key(Key::Escape)]),
                        _ => windows.close(id),
                    }
                    if shell.is_open(over) {
                        windows.frame(shell);
                    }
                    while windows.children().len() > usize::from(pane == Pane::Import) {
                        assert_eq!(windows.next_frame(), Duration::ZERO, "{pane:?}: {way}");
                        windows.frame(shell);
                    }
                    assert!(!shell.is_open(over), "{pane:?}: {way}");
                    // Import goes on; an export that is to write nothing is over.
                    let left = if pane == Pane::Import {
                        vec![under]
                    } else {
                        Vec::new()
                    };
                    assert_eq!(windows.children(), left, "{pane:?}: {way}");
                    assert_eq!(shell.is_open(pane), !left.is_empty(), "{pane:?}: {way}");
                });
            }
        }
    }
}

#[test]
fn a_box_over_import_that_can_have_no_window_brings_all_of_it_inside() {
    for (pane, over) in FILES {
        with_devices(|shell, windows, _| {
            bring_up(shell, windows, pane);
            windows.opens.set(false);
            open(shell, over);
            for _ in 0..4 {
                windows.frame(shell);
            }
            assert!(windows.children().is_empty());
            assert!(shell.is_open(over) && shell.is_open(pane));
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            assert!(!shell.is_open(over), "the box's");
        });
    }
}

/// A folder is chosen, nothing in it is a preset, then something is: the window becomes the
/// summary, taller, and OK closes it.
#[test]
fn presets_are_imported_from_the_folder_the_picker_answers_with() {
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, true);
            }
            let dir = tempfile::tempdir().expect("temp dir");
            let id = bring_up(shell, windows, Pane::Import);
            let import = || presets_button(windows, id, "Import");
            windows.click(shell, id, import());
            assert!(!shell.is_open(Pane::ImportBox), "no folder yet");
            let (answer, picker) = crossbeam_channel::bounded(1);
            shell.folder_picker = Some(picker);
            // The picker has the focus, and is no window of this thread's.
            windows.focus(None);
            windows.frame(shell);
            (answer.send(Some(dir.path().to_owned()))).expect("waited for");
            windows.focus(Some(id));
            windows.frame(shell);
            assert!(shell.folder_picker.is_none());
            windows.click(shell, id, import());
            windows.frame(shell);
            let notice = own(shell, Pane::ImportBox);
            windows.focus(Some(notice));
            windows.give(notice, [key(Key::Escape)]);
            windows.frame(shell);
            windows.frame(shell);
            assert_eq!(windows.children(), [id]);

            let preset = crossfx_core::Preset {
                name: "Mine".to_owned(),
                ..crossfx_core::Preset::default()
            };
            crossfx_preset::save(&preset, &dir.path().join("Mine.fac")).expect("written");
            windows.focus(Some(id));
            windows.click(shell, id, import());
            windows.frame(shell);
            let summary = shell.import.as_ref().expect("open").summary.clone();
            assert_eq!(summary.expect("done").imported, ["Mine"]);
            let window = windows.window(id).expect("there");
            assert_eq!(window.pixels, presets::summary::WINDOW_SIZE);
            assert_eq!(window.kept_in_sight, [presets::summary::WINDOW_SIZE.y]);
            assert_eq!(windows.created().len(), 2, "the same window");
            windows.frame(shell);
            windows.click(shell, id, text(windows, id, "OK"));
            windows.frame(shell);
            assert!(shell.import.is_none() && windows.children().is_empty());
        });
    }
}

/// The middle of the button `named` of a dialog whose title may say the same.
fn presets_button(windows: &Windows, id: ViewportId, named: &str) -> Pos2 {
    let mut found = texts(windows, id)
        .into_iter()
        .filter(|(text, _)| text == named);
    found.next_back().expect("the button").1.center()
}

/// Settings come from the tray, and Import stays over them as it was (Р4 of the design).
#[test]
fn settings_asked_for_in_the_tray_come_up_under_import_and_export() {
    for (pane, over) in FILES {
        for with_box in [false, true] {
            with_devices(|shell, windows, _| {
                let mut top = bring_up(shell, windows, pane);
                let lowest = top;
                if with_box {
                    top = bring_up(shell, windows, over);
                }
                let (tray, commands) = crossbeam_channel::unbounded();
                shell.rt.tray_rx = commands;
                (tray.send(crossfx_app::tray::TrayCommand::OpenSettings)).expect("heard");
                windows.frame(shell);
                let settings = own(shell, Pane::Settings);
                let window = |id| windows.window(id).expect("there");
                assert_eq!(window(settings).owner, Some(ROOT));
                assert_eq!(window(lowest).owner, Some(settings));
                assert_eq!(window(settings).builder.active, Some(false));
                assert_eq!(shell.windows.top(), Some(top));
                windows.frame(shell);
                assert!(window(top).focused, "what `Open` raises hands the focus on");
                windows.click(shell, settings, cross(settings::WINDOW_SIZE));
                assert!(shell.settings.is_some() && shell.is_open(pane));
                shell.import = None;
                shell.export = None;
                windows.frame(shell);
                assert_eq!(windows.children(), [settings]);
                windows.click(shell, settings, cross(settings::WINDOW_SIZE));
                assert!(shell.settings.is_none(), "they answer now");
            });
        }
    }
}

type Out<'a> = &'a dyn Fn(&mut Shell<'_>, &Windows, ViewportId);

/// Every way out of a wizard's window, by which nothing it plays or listens to goes on.
const OUT: [(&str, Out<'static>); 5] = [
    ("✕", &|shell, windows, id| {
        windows.click(shell, id, cross(size(windows, id)));
    }),
    ("Escape", &|_, windows, id| {
        windows.give(id, [key(Key::Escape)]);
    }),
    ("Escape in Settings", &|shell, windows, _| {
        windows.give(own(shell, Pane::Settings), [key(Key::Escape)]);
    }),
    ("Escape in the main window", &|_, windows, _| {
        windows.give(ROOT, [key(Key::Escape)]);
    }),
    ("Alt+F4", &|_, windows, id| windows.close(id)),
];

#[test]
fn each_way_out_of_settings_and_of_the_list_of_changes_closes_that_one_alone() {
    for twice in [false, true] {
        for pane in [Pane::Changelog, Pane::Settings] {
            for (way, out) in OUT {
                with_devices(|shell, windows, _| {
                    if twice {
                        draw_twice(windows, true);
                    }
                    let mut id = bring_up(shell, windows, Pane::Settings);
                    if pane == Pane::Changelog {
                        id = bring_up(shell, windows, pane);
                    }
                    // What brings the frames of a window that has just come up is over.
                    for _ in 0..5 {
                        windows.frame(shell);
                    }
                    out(shell, windows, id);
                    if shell.is_open(pane) {
                        windows.frame(shell);
                    }
                    if shell.is_open(pane) {
                        windows.frame(shell);
                    }
                    assert!(!shell.is_open(pane), "{pane:?}: {way}");
                    let settings = pane == Pane::Changelog;
                    assert_eq!(shell.settings.is_some(), settings, "{pane:?}: {way}");
                    if windows.window(id).is_some() {
                        assert_eq!(windows.next_frame(), Duration::ZERO, "{pane:?}: {way}");
                        windows.frame(shell);
                    }
                    assert!(windows.window(id).is_none(), "{pane:?}: {way}");
                });
            }
        }
    }
}

/// Windows leaves it to another program, whose window then covers the main one: closing the list of
/// changes and then Settings looked like CrossFX closing itself.
#[test]
fn the_focus_goes_to_the_window_under_each_that_closes() {
    let stacks: [&[Pane]; 6] = [
        &[Pane::Settings, Pane::Changelog],
        &[Pane::Settings, Pane::Calibration, Pane::Question],
        &[Pane::Settings, Pane::OutputCalibration, Pane::Question],
        &[Pane::Import, Pane::ImportBox],
        &[Pane::Export, Pane::ExportBox],
        &[
            Pane::Settings,
            Pane::Import,
            Pane::ImportBox,
            Pane::Question,
        ],
    ];
    let ways = ["✕", "Escape", "Alt+F4"];
    for (stack, way) in stacks.into_iter().flat_map(|it| ways.map(|way| (it, way))) {
        for twice in [false, true] {
            with_devices(|shell, windows, _| {
                if twice {
                    draw_twice(windows, true);
                }
                let mut up: Vec<_> = (stack.iter())
                    .map(|&pane| (pane, bring_up(shell, windows, pane)))
                    .collect();
                while let Some(&(pane, id)) = up.last() {
                    match way {
                        "✕" => windows.click(shell, id, cross(size(windows, id))),
                        "Escape" => windows.give(id, [key(Key::Escape)]),
                        _ => windows.close(id),
                    }
                    let case = format!("{stack:?}, {pane:?}, {way}, twice: {twice}");
                    // In the very frame it goes, not only once the focus has been put right.
                    let mut frames = 0;
                    while windows.window(id).is_some() {
                        assert!(frames < 5, "{case}");
                        windows.frame(shell);
                        frames += 1;
                    }
                    // The export goes with the box over it, one frame later.
                    for _ in 0..5 {
                        up.retain(|&(pane, _)| shell.windows.window(pane).is_some());
                        let under = up.last().map_or(ROOT, |&(_, id)| id);
                        assert!(windows.window(under).expect("there").focused, "{case}");
                        windows.frame(shell);
                    }
                }
                assert!(!windows.closed());
            });
        }
    }
}

/// The new one is not shown before the frame is over, and takes the focus by itself then.
#[test]
fn a_dialog_that_comes_as_another_goes_is_not_given_the_focus_unseen() {
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, true);
            }
            let settings = bring_up(shell, windows, Pane::Settings);
            let changes = bring_up(shell, windows, Pane::Changelog);
            shell.changelog = false;
            open(shell, Pane::Question);
            windows.frame(shell);
            assert!(windows.window(changes).is_none());
            let question = own(shell, Pane::Question);
            assert!(windows.window(question).expect("there").visible, "by now");
            assert!(windows.window(settings).expect("there").focused, "{twice}");
            windows.frame(shell);
            windows.frame(shell);
            assert!(windows.window(question).expect("there").focused, "{twice}");
        });
    }
}

#[test]
fn windows_that_go_together_leave_the_focus_to_the_main_one_and_take_it_from_no_other_program() {
    for elsewhere in [false, true] {
        with_devices(|shell, windows, _| {
            bring_up(shell, windows, Pane::Settings);
            bring_up(shell, windows, Pane::Changelog);
            if elsewhere {
                windows.focus(None);
            }
            (shell.settings, shell.changelog) = (None, false);
            windows.frame(shell);
            assert!(windows.children().is_empty());
            let main = windows.window(ROOT).expect("there");
            assert_eq!(main.focused, !elsewhere);
        });
    }
}

#[test]
fn each_way_out_of_the_microphones_calibration_lets_the_microphone_go() {
    for twice in [false, true] {
        for (way, out) in OUT {
            with_devices(|shell, windows, _| {
                if twice {
                    draw_twice(windows, true);
                }
                bring_up(shell, windows, Pane::Settings);
                let id = bring_up(shell, windows, Pane::Calibration);
                windows.click(shell, id, text(windows, id, "Start"));
                assert!(shell.rt.app.calibration_is_live(), "{way}");
                windows.frame(shell);
                out(shell, windows, id);
                windows.frame(shell);
                windows.frame(shell);
                assert!(!shell.rt.app.calibration_open(), "{way}");
                assert!(shell.calibration.is_none() && shell.settings.is_some());
                windows.frame(shell);
                assert!(windows.window(id).is_none(), "{way}");
            });
        }
    }
}

/// Take the output's calibration to its first test sound.
fn play(shell: &mut Shell<'_>, windows: &Windows, engine: &FakeEngine) {
    let app = &mut shell.rt.app;
    app.handle_output_calibration(OcAction::Begin);
    app.handle_output_calibration(OcAction::Listen(Listener::Headphones));
    app.handle_output_calibration(OcAction::Play(0));
    assert!(app.output_calibration_is_live());
    windows.frame(shell);
    assert!(told(engine, |sent| matches!(sent, UiToAudio::PlayProbe(_))));
}

#[test]
fn each_way_out_of_the_outputs_calibration_stops_its_sound() {
    let stop = |sent: &UiToAudio| matches!(sent, UiToAudio::StopProbe);
    for twice in [false, true] {
        for (way, out) in OUT {
            with_devices(|shell, windows, engine| {
                if twice {
                    draw_twice(windows, true);
                }
                bring_up(shell, windows, Pane::Settings);
                let id = bring_up(shell, windows, Pane::OutputCalibration);
                play(shell, windows, engine);
                out(shell, windows, id);
                windows.frame(shell);
                windows.frame(shell);
                assert!(told(engine, stop), "{way}");
                assert!(!shell.rt.app.output_calibration_is_live(), "{way}");
                if way.starts_with("Escape") {
                    // The first is for the sound alone.
                    assert!(shell.rt.app.output_calibration_open(), "{way}");
                    out(shell, windows, id);
                    windows.frame(shell);
                    windows.frame(shell);
                }
                assert!(!shell.rt.app.output_calibration_open(), "{way}");
                assert!(shell.output_calibration.is_none() && shell.settings.is_some());
                windows.frame(shell);
                assert!(windows.window(id).is_none(), "{way}");
            });
        }
    }
}

#[test]
fn the_main_window_going_ends_both_calibrations() {
    use crate::WindowExit;
    #[derive(Debug, Clone, Copy)]
    enum Goes {
        Closed(WindowExit),
        /// With a tray icon to stay in or without.
        Failed(bool),
        /// One that «Like the original FxSound LLC» had raised for a command line.
        FailedRaised,
    }
    for goes in [
        Goes::Closed(WindowExit::Hidden),
        Goes::Closed(WindowExit::Quit),
        Goes::Failed(true),
        Goes::Failed(false),
        Goes::FailedRaised,
    ] {
        for wizard in [Pane::Calibration, Pane::OutputCalibration] {
            let dir = tempfile::tempdir().expect("temp dir");
            let (mut rt, engine) = runtime(dir.path());
            let windows = Windows::new(crossfx_ui::window_size(rt.app.state.view));
            let mut shell = shell(&mut rt, &windows);
            windows.frame(&mut shell);
            bring_up(&mut shell, &windows, Pane::Settings);
            bring_up(&mut shell, &windows, wizard);
            if wizard == Pane::Calibration {
                let app = &mut shell.rt.app;
                app.handle_calibration(crossfx_ui::dialogs::CalibrationAction::Start);
                assert!(app.calibration_is_live());
            } else {
                play(&mut shell, &windows, &engine);
            }
            windows.close(ROOT);
            windows.frame(&mut shell);
            assert!(windows.closed());
            drop(shell);
            match goes {
                Goes::Closed(exit) => {
                    rt.exit = exit;
                    rt.window_closed(true);
                }
                Goes::Failed(tray) => assert_eq!(rt.window_failed(&"no window", tray), tray),
                Goes::FailedRaised => {
                    rt.only_raised_like_windows = true;
                    assert!(rt.window_failed(&"no window", false));
                }
            }
            assert!(!rt.app.calibration_open() && !rt.app.output_calibration_open());
            if wizard == Pane::OutputCalibration {
                let stop = |sent: &UiToAudio| matches!(sent, UiToAudio::StopProbe);
                assert!(told(&engine, stop), "{goes:?}");
            }
            assert!(
                rt.panes.settings.is_some(),
                "they are there again next time"
            );
        }
    }
}

/// Hidden with the main window, neither goes on by itself.
#[cfg(windows)]
#[test]
fn a_minimised_main_window_stops_a_wizards_sound_and_keeps_its_window() {
    with_devices(|shell, windows, engine| {
        bring_up(shell, windows, Pane::Settings);
        let id = bring_up(shell, windows, Pane::OutputCalibration);
        play(shell, windows, engine);
        windows.minimise(ROOT, true);
        windows.frame(shell);
        windows.frame(shell);
        assert!(told(engine, |sent| matches!(sent, UiToAudio::StopProbe)));
        assert!(!shell.rt.app.output_calibration_is_live());
        windows.minimise(ROOT, false);
        windows.frame(shell);
        windows.frame(shell);
        assert!(shell.rt.app.output_calibration_open());
        assert_eq!(own(shell, Pane::OutputCalibration), id);
    });
}

#[test]
fn the_system_going_to_sleep_stops_a_wizards_sound_and_leaves_its_window_open() {
    with_devices(|shell, windows, engine| {
        let (says, heard) = crossbeam_channel::unbounded();
        shell.rt.sleep_rx = heard;
        bring_up(shell, windows, Pane::Settings);
        let id = bring_up(shell, windows, Pane::OutputCalibration);
        play(shell, windows, engine);
        says.send(true).expect("heard");
        windows.frame(shell);
        let sent = engine.take_sent();
        let at = |wanted: fn(&UiToAudio) -> bool| sent.iter().position(wanted);
        let stopped = at(|sent| matches!(sent, UiToAudio::StopProbe)).expect("the sound");
        let slept = at(|sent| matches!(sent, UiToAudio::SystemSleeping(true))).expect("told");
        assert!(stopped < slept, "before the engine sleeps");
        assert!(!shell.rt.app.output_calibration_is_live());
        says.send(false).expect("heard");
        windows.frame(shell);
        windows.frame(shell);
        assert!(shell.rt.app.output_calibration_open());
        assert_eq!(own(shell, Pane::OutputCalibration), id);
        assert!(!told(engine, |sent| matches!(
            sent,
            UiToAudio::PlayProbe(_)
        )));
        // It can be played again.
        shell.rt.app.handle_output_calibration(OcAction::Play(0));
        assert!(shell.rt.app.output_calibration_is_live());
    });
}

/// The calibration is of the device it was opened for.
#[test]
fn another_device_closes_the_outputs_calibration_and_its_window_and_leaves_settings() {
    for place in [Some("{0.0.0.00000000}.{headphones}"), None] {
        with_devices(|shell, windows, engine| {
            let settings = bring_up(shell, windows, Pane::Settings);
            bring_up(shell, windows, Pane::OutputCalibration);
            play(shell, windows, engine);
            let place = place.map(|device| (device.to_owned(), String::new()));
            engine.feed(AudioToUi::CalibrationPlace(place));
            windows.frame(shell);
            assert!(told(engine, |sent| matches!(sent, UiToAudio::StopProbe)));
            assert!(!shell.rt.app.output_calibration_open());
            windows.frame(shell);
            assert_eq!(windows.children(), [settings]);
            windows.give(settings, [key(Key::Escape)]);
            windows.frame(shell);
            assert!(shell.settings.is_none(), "it answers again");
        });
    }
}

#[test]
fn the_microphone_going_ends_its_measurement_and_leaves_the_window_to_say_so() {
    with_devices(|shell, windows, engine| {
        bring_up(shell, windows, Pane::Settings);
        let id = bring_up(shell, windows, Pane::Calibration);
        windows.click(shell, id, text(windows, id, "Start"));
        let sounding = Meters {
            input_rms_db: -60.0,
            active: true,
            ..Meters::default()
        };
        engine.set_meters(DeviceDirection::Input, sounding);
        windows.frame(shell);
        windows.frame(shell);
        let phase = |shell: &Shell<'_>| shell.rt.app.calibration_view().expect("open").phase;
        assert_eq!(phase(shell), CalibrationPhase::Silence);
        engine.feed(AudioToUi::Devices(Vec::new()));
        engine.feed(AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: None,
        });
        windows.frame(shell);
        windows.frame(shell);
        assert!(!shell.rt.app.calibration_is_live());
        assert_eq!(phase(shell), CalibrationPhase::Failed);
        assert_eq!(own(shell, Pane::Calibration), id);
    });
}

/// Take the output's calibration to the page of a profile that can be compared.
fn on_a_profile(shell: &mut Shell<'_>, windows: &Windows) {
    let app = &mut shell.rt.app;
    app.handle_output_calibration(OcAction::OpenProfile);
    app.import_headphone_profile(Some("one.txt"), Some(PROFILE.as_bytes()));
    windows.frame(shell);
    windows.frame(shell);
    assert_eq!(comparing(shell), Some(false));
}

/// Whether the profile rests for the comparison, on its page.
fn comparing(shell: &Shell<'_>) -> Option<bool> {
    let view = shell.rt.app.output_calibration_view()?;
    view.profile_page.map(|page| page.comparing)
}

#[test]
fn hold_to_compare_is_let_go_as_its_window_loses_the_focus_or_gets_a_question_over_it() {
    for twice in [false, true] {
        for question in [false, true] {
            with_devices(|shell, windows, _| {
                if twice {
                    draw_twice(windows, true);
                }
                bring_up(shell, windows, Pane::Settings);
                let id = bring_up(shell, windows, Pane::OutputCalibration);
                on_a_profile(shell, windows);
                let hold = text(windows, id, output_calibration::HOLD_TO_COMPARE);
                press(shell, windows, id, hold);
                for _ in 0..3 {
                    windows.frame(shell);
                    assert_eq!(comparing(shell), Some(true), "held");
                }
                if question {
                    open(shell, Pane::Question);
                } else {
                    windows.focus(None);
                }
                // The button is still down, and nobody will say that it came up.
                for _ in 0..4 {
                    windows.frame(shell);
                    assert_eq!(comparing(shell), Some(false), "question: {question}");
                }
                assert!(shell.rt.app.output_calibration_open());
                shell.confirm = None;
                windows.focus(Some(id));
                for _ in 0..3 {
                    windows.frame(shell);
                    assert_eq!(comparing(shell), Some(false), "not by itself");
                }
                press(shell, windows, id, hold);
                windows.frame(shell);
                assert_eq!(comparing(shell), Some(true), "it can be held again");
            });
        }
    }
}

/// Where the slider of the visualizer's strength is in Settings ▸ Appearance, scrolled to.
fn intensity(shell: &mut Shell<'_>, windows: &Windows, id: ViewportId) -> Pos2 {
    let middle = (settings::WINDOW_SIZE / 2.0).to_pos2() + vec2(60.0, 0.0);
    for _ in 0..40 {
        let caption = texts(windows, id)
            .into_iter()
            .find(|(text, _)| text == "Visualizer intensity");
        if let Some((_, at)) = caption
            && at.bottom() < settings::WINDOW_SIZE.y - 80.0
        {
            return pos2(middle.x, at.bottom() + 16.0);
        }
        windows.give(id, [Event::PointerMoved(middle), wheel(60.0)]);
        for _ in 0..15 {
            windows.frame(shell);
        }
    }
    panic!("there is no such slider");
}

/// That slider chooses only as it is let go of, and the focus going elsewhere is no choice.
#[test]
fn a_slider_that_chooses_when_let_go_of_chooses_nothing_as_the_window_loses_the_focus() {
    use crossfx_core::parity::WindowsParity;
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, true);
            }
            let id = bring_up(shell, windows, Pane::Settings);
            shell.settings.as_mut().expect("open").tab = SettingsTab::Experimental;
            windows.frame(shell);
            windows.frame(shell);
            let any = egui::Rect::from_min_size(Pos2::ZERO, settings::WINDOW_SIZE);
            let up = settings::parity_label_rect(any, 0).center().y
                - settings::parity_slider_rect(any).center().y;
            let [off, interface] = [WindowsParity::Off, WindowsParity::Interface]
                .map(|level| text(windows, id, level.label()) - vec2(0.0, up));
            let drag = |shell: &mut Shell<'_>| {
                press(shell, windows, id, off);
                windows.give(id, [Event::PointerMoved(interface)]);
                windows.frame(shell);
                windows.frame(shell);
            };
            let chosen = |shell: &Shell<'_>| shell.rt.app.settings_state().settings.windows_parity;
            drag(shell);
            windows.focus(None);
            for _ in 0..4 {
                windows.frame(shell);
                assert_eq!(chosen(shell), WindowsParity::Off, "twice: {twice}");
            }
            windows.focus(Some(id));
            windows.give(id, [button(interface, false)]);
            windows.frame(shell);
            assert_eq!(chosen(shell), WindowsParity::Off, "twice: {twice}");
            drag(shell);
            windows.give(id, [button(interface, false)]);
            windows.frame(shell);
            windows.frame(shell);
            assert_eq!(chosen(shell), WindowsParity::Interface, "it does choose");
        });
    }
}

/// The automatic preset switches wait for the hand in Settings as for one in the main window, and
/// go on as the button is let go of elsewhere.
#[test]
fn a_slider_in_settings_is_the_hands_until_their_window_loses_the_focus() {
    with_devices(|shell, windows, _| {
        let id = bring_up(shell, windows, Pane::Settings);
        shell.settings.as_mut().expect("open").tab = SettingsTab::Appearance;
        windows.frame(shell);
        windows.frame(shell);
        let at = intensity(shell, windows, id);
        let now = |shell: &Shell<'_>| shell.rt.app.settings_state().settings.visualizer_intensity;
        let before = now(shell);
        press(shell, windows, id, at);
        windows.give(id, [Event::PointerMoved(at + vec2(40.0, 0.0))]);
        windows.frame(shell);
        let moved = now(shell);
        assert_ne!(moved, before);
        assert!(
            shell.hand.held && shell.hand.input,
            "noted for the main window"
        );
        windows.focus(None);
        windows.frame(shell);
        assert!(!shell.hand.held);
        for by in [80.0, -80.0] {
            windows.give(id, [Event::PointerMoved(at + vec2(by, 0.0))]);
            windows.frame(shell);
        }
        assert_eq!(now(shell), moved, "it is held no more");
    });
}

/// On Linux no row records.
#[cfg(windows)]
#[test]
fn a_row_records_keys_only_while_settings_have_the_focus_and_nothing_over_them() {
    with_devices(|shell, windows, _| {
        shell.rt.app.serve_no_hotkeys_for_tests();
        let id = bring_up(shell, windows, Pane::Settings);
        shell.settings.as_mut().expect("open").tab = SettingsTab::General;
        type Loss<'a> = &'a dyn Fn(&mut Shell<'_>, &Windows);
        let losses: [(&str, Loss<'_>); 5] = [
            ("another program", &|_, windows| windows.focus(None)),
            ("the main window", &|_, windows| windows.focus(Some(ROOT))),
            ("a question", &|shell, _| {
                shell.confirm = Some(Confirm::ResetPresets);
            }),
            ("another tab", &|shell, _| {
                shell.settings.as_mut().expect("open").tab = SettingsTab::Audio;
            }),
            ("closed", &|_, windows| windows.close(id)),
        ];
        for (loss, lose) in losses {
            shell
                .rt
                .app
                .record_hotkey(crossfx_core::hotkeys::HotkeyCommand::ALL[0]);
            for _ in 0..3 {
                windows.frame(shell);
                assert!(shell.rt.app.recording_hotkey().is_some(), "{loss}");
            }
            lose(shell, windows);
            windows.frame(shell);
            windows.frame(shell);
            assert!(shell.rt.app.recording_hotkey().is_none(), "{loss}");
            shell.confirm = None;
            if let Some(settings) = &mut shell.settings {
                settings.tab = SettingsTab::General;
                windows.focus(Some(id));
            }
            windows.frame(shell);
            windows.frame(shell);
        }
        assert!(shell.settings.is_none());
    });
}

/// Ask for the window as the tray's Open and a second start of CrossFX do.
fn show(shell: &mut Shell<'_>, windows: &Windows) {
    let (tray, commands) = crossbeam_channel::unbounded();
    shell.rt.tray_rx = commands;
    (tray.send(crossfx_app::tray::TrayCommand::Open)).expect("heard");
    windows.frame(shell);
}

/// winit makes up a press of Alt to raise a window that is not in front, and Settings are.
#[cfg(windows)]
#[test]
fn the_window_asked_for_while_a_row_records_makes_up_no_key_and_the_row_goes_on() {
    with_devices(|shell, windows, _| {
        shell.rt.app.serve_no_hotkeys_for_tests();
        let id = bring_up(shell, windows, Pane::Settings);
        shell.settings.as_mut().expect("open").tab = SettingsTab::General;
        let row = crossfx_core::hotkeys::HotkeyCommand::ALL[0];
        shell.rt.app.record_hotkey(row);
        windows.frame(shell);
        windows.take_commands(ROOT);
        for _ in 0..2 {
            show(shell, windows);
            windows.frame(shell);
            assert!(
                !windows
                    .take_commands(ROOT)
                    .contains(&ViewportCommand::Focus)
            );
            assert!(windows.window(id).expect("there").focused);
            assert!(shell.rt.app.recording_hotkey().is_some());
        }
    });
}

#[test]
fn the_window_asked_for_from_another_program_gives_the_focus_to_the_top_dialog() {
    for locked in [false, true] {
        for over in [Pane::Calibration, Pane::Question] {
            with_devices(|shell, windows, _| {
                bring_up(shell, windows, Pane::Settings);
                let top = bring_up(shell, windows, over);
                windows.focus(None);
                windows.frame(shell);
                windows.locked.set(locked);
                windows.take_commands(ROOT);
                show(shell, windows);
                // Only where nothing else brings it to the front.
                let asked = windows
                    .take_commands(ROOT)
                    .contains(&ViewportCommand::Focus);
                assert_eq!(asked, locked, "{over:?}");
                windows.frame(shell);
                assert!(windows.window(top).expect("there").focused, "{over:?}");
                assert!(shell.is_open(over) && shell.settings.is_some());
            });
        }
    }
}

/// With no dialog it is as it was.
#[test]
fn the_window_asked_for_with_nothing_over_it_gets_the_focus_itself() {
    with_devices(|shell, windows, _| {
        windows.focus(None);
        windows.frame(shell);
        windows.take_commands(ROOT);
        show(shell, windows);
        assert!(
            windows
                .take_commands(ROOT)
                .contains(&ViewportCommand::Focus)
        );
        assert!(windows.window(ROOT).expect("there").focused);
    });
}

#[cfg(windows)]
#[test]
fn a_minimised_window_asked_for_comes_back_with_its_dialogs_and_the_top_one_has_the_focus() {
    with_devices(|shell, windows, _| {
        let settings = bring_up(shell, windows, Pane::Settings);
        let top = bring_up(shell, windows, Pane::Changelog);
        windows.focus(None);
        windows.minimise(ROOT, true);
        for _ in 0..3 {
            windows.frame(shell);
        }
        assert!(shell.minimised);
        show(shell, windows);
        assert!(!windows.window(ROOT).expect("there").minimised);
        windows.frame(shell);
        windows.frame(shell);
        assert!(windows.window(top).expect("there").focused);
        assert_eq!(windows.children(), [settings, top]);
        assert_eq!(windows.created(), [settings, top]);
        assert!(!windows.window(top).expect("there").shapes.is_empty());
    });
}

/// Hide the window, or have it fail, and bring up the next one. `test` is given both ends.
fn hidden_and_shown(
    fails: bool,
    before: impl FnOnce(&mut Shell<'_>, &Windows),
    meanwhile: impl FnOnce(&mut Runtime),
    after: impl FnOnce(&mut Shell<'_>, &Windows),
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut rt, _engine) = runtime(dir.path());
    let size = crossfx_ui::window_size(rt.app.state.view);
    let windows = Windows::new(size);
    let mut first = shell(&mut rt, &windows);
    windows.frame(&mut first);
    before(&mut first, &windows);
    windows.close(ROOT);
    windows.frame(&mut first);
    assert!(windows.closed());
    drop(first);
    if fails {
        assert!(rt.window_failed(&"no window", true));
    } else {
        rt.window_closed(true);
    }
    meanwhile(&mut rt);
    let windows = Windows::new(size);
    let mut second = shell(&mut rt, &windows);
    windows.frame(&mut second);
    assert!(windows.children().is_empty(), "the main window comes first");
    windows.frame(&mut second);
    after(&mut second, &windows);
}

#[test]
fn a_window_hidden_or_failed_and_shown_again_has_its_dialogs_over_it_in_order() {
    for fails in [false, true] {
        let (answer, picker) = crossbeam_channel::bounded(1);
        let folder = std::path::PathBuf::from("presets");
        let answered = folder.clone();
        hidden_and_shown(
            fails,
            |shell, windows| {
                bring_up(shell, windows, Pane::Settings);
                shell.settings.as_mut().expect("open").tab = SettingsTab::Appearance;
                bring_up(shell, windows, Pane::Changelog);
                bring_up(shell, windows, Pane::Import);
                shell.folder_picker = Some(picker);
                bring_up(shell, windows, Pane::ImportBox);
                shell
                    .pending_confirms
                    .push_back(Confirm::RemoveDriverShared);
                windows.frame(shell);
                assert_eq!(windows.children().len(), 4, "one at a time");
            },
            |rt| {
                // The picker is a window of its own thread's, and outlives this one.
                (answer.send(Some(answered))).expect("waited for");
                rt.tick();
            },
            |shell, windows| {
                let panes = [
                    Pane::Settings,
                    Pane::Changelog,
                    Pane::Import,
                    Pane::ImportBox,
                ];
                let ids = panes.map(|pane| own(shell, pane));
                assert_eq!(windows.children(), ids);
                let mut under = ROOT;
                for id in ids {
                    let window = windows.window(id).expect("there");
                    assert!(window.visible);
                    assert_eq!(window.owner, Some(under));
                    assert_eq!(window.builder.active, Some(id == ids[3]));
                    under = id;
                }
                let tab = shell.settings.as_ref().map(|it| it.tab);
                assert_eq!(tab, Some(SettingsTab::Appearance));
                let import = shell.import.as_ref().expect("open");
                assert_eq!(import.folder.as_ref(), Some(&folder));
                // The question that waited comes up once nothing is before it.
                shell.import = None;
                shell.changelog = false;
                windows.frame(shell);
                windows.frame(shell);
                assert_eq!(shell.confirm, Some(Confirm::RemoveDriverShared));
                let question = windows.window(own(shell, Pane::Question)).expect("there");
                assert_eq!(question.owner, Some(ids[0]));
            },
        );
    }
}

/// A display driver that would not have one more window may well do so later.
#[test]
fn dialogs_drawn_inside_for_want_of_a_window_are_in_windows_again_the_next_time() {
    hidden_and_shown(
        false,
        |shell, windows| {
            windows.opens.set(false);
            open(shell, Pane::Settings);
            windows.frame(shell);
            windows.frame(shell);
            assert!(windows.children().is_empty() && !shell.windows.are_used());
        },
        |_| {},
        |shell, windows| {
            assert_eq!(windows.children(), [own(shell, Pane::Settings)]);
        },
    );
}

/// A start in the tray that found no tray, with Settings asked for meanwhile.
#[cfg(windows)]
#[test]
fn a_window_that_starts_minimised_brings_its_dialogs_up_as_it_is_brought_back() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut rt, _engine) = runtime(dir.path());
    rt.start_minimised = true;
    rt.settings_requested = true;
    let windows = Windows::new(crossfx_ui::window_size(rt.app.state.view));
    windows.focus(None);
    let mut shell = shell(&mut rt, &windows);
    for _ in 0..4 {
        windows.frame(&mut shell);
        assert!(windows.children().is_empty() && shell.settings.is_some());
    }
    assert!(windows.window(ROOT).expect("there").minimised);
    windows.minimise(ROOT, false);
    windows.focus(Some(ROOT));
    for _ in 0..3 {
        windows.frame(&mut shell);
    }
    let settings = own(&shell, Pane::Settings);
    let window = windows.window(settings).expect("there");
    assert!(window.visible && window.focused);
}

#[test]
fn device_effects_are_read_whenever_settings_get_the_focus_and_no_more() {
    let read = |engine: &FakeEngine| {
        let sent = engine.take_sent();
        let reads = sent.iter();
        reads
            .filter(|sent| matches!(sent, UiToAudio::ReadDeviceEffects(_)))
            .count()
    };
    with_devices(|shell, windows, engine| {
        shell.open_device_effects();
        windows.frame(shell);
        let id = own(shell, Pane::Settings);
        windows.focus(Some(id));
        read(engine);
        windows.focus(None);
        windows.frame(shell);
        assert_eq!(read(engine), 0);
        for _ in 0..2 {
            windows.focus(Some(id));
            for _ in 0..3 {
                windows.frame(shell);
            }
            assert_eq!(read(engine), 1);
            windows.focus(None);
            windows.frame(shell);
            windows.frame(shell);
            assert_eq!(read(engine), 0);
        }
    });
}

#[test]
fn a_dialog_inside_settings_has_their_escape_first_and_its_bar_moves_their_window() {
    with_devices(|shell, windows, _| {
        shell.open_device_effects();
        windows.frame(shell);
        let id = own(shell, Pane::Settings);
        windows.focus(Some(id));
        windows.frame(shell);
        assert_eq!(windows.children(), [id], "it is drawn in theirs");
        windows.take_commands(id);
        let at = text(windows, id, "Device effects");
        press(shell, windows, id, at);
        windows.give(id, [Event::PointerMoved(at + vec2(12.0, 0.0))]);
        windows.frame(shell);
        assert_eq!(windows.take_commands(id), [ViewportCommand::StartDrag]);
        windows.give(id, [button(at, false)]);
        windows.frame(shell);

        windows.give(id, [key(Key::Escape)]);
        windows.frame(shell);
        let open = |shell: &Shell<'_>| shell.settings.as_ref().map(|it| it.device_effects_open);
        assert_eq!(open(shell), Some(false));
        windows.frame(shell);
        let bar = pos2(settings::WINDOW_SIZE.x / 2.0, 20.0);
        press(shell, windows, id, bar);
        windows.give(id, [Event::PointerMoved(bar + vec2(12.0, 0.0))]);
        windows.frame(shell);
        assert_eq!(windows.take_commands(id), [ViewportCommand::StartDrag]);
        windows.give(id, [button(bar, false)]);
        windows.frame(shell);
        windows.give(ROOT, [key(Key::Escape)]);
        windows.frame(shell);
        assert!(shell.settings.is_none(), "pressed in the main window");
    });
}

#[test]
fn the_keyboard_goes_round_in_the_window_that_has_it() {
    with_devices(|shell, windows, _| {
        let id = bring_up(shell, windows, Pane::Settings);
        // The widget with the keyboard, which egui keeps for each window apart.
        let seen = Arc::new(Mutex::new(HashMap::new()));
        let noted = Arc::clone(&seen);
        let note = move |ui: &mut egui::Ui| {
            let ctx = ui.ctx();
            let focused = ctx.memory(|memory| memory.focused());
            (noted.lock().expect("no panic")).insert(ctx.viewport_id(), focused);
        };
        windows.ctx.on_end_pass("the keyboard", Arc::new(note));
        let focused = |of| seen.lock().expect("no panic").get(&of).copied().flatten();
        windows.give(ROOT, [key(Key::Tab)]);
        windows.frame(shell);
        windows.frame(shell);
        assert_eq!((focused(ROOT), focused(id)), (None, None));
        let mut had = Vec::new();
        for _ in 0..3 {
            windows.give(id, [key(Key::Tab)]);
            windows.frame(shell);
            windows.frame(shell);
            let now = focused(id).expect("something in Settings");
            assert!(!had.contains(&now), "it goes on");
            had.push(now);
        }
        assert_eq!(focused(ROOT), None);
    });
}

#[test]
fn a_list_of_settings_hangs_inside_their_window() {
    with_devices(|shell, windows, _| {
        let id = bring_up(shell, windows, Pane::Settings);
        shell.settings.as_mut().expect("open").tab = SettingsTab::General;
        windows.frame(shell);
        windows.frame(shell);
        let mut shown = texts(windows, id).into_iter();
        let language = shown.find(|(text, _)| text.starts_with("System language"));
        windows.click(shell, id, language.expect("the languages").1.center());
        windows.frame(shell);
        assert!(egui::Popup::is_any_open(&windows.ctx) || shell.hand.list);
        let bounds = egui::Rect::from_min_size(Pos2::ZERO, settings::WINDOW_SIZE);
        let shown = windows.window(id).expect("there").shapes;
        for clipped in &shown {
            let seen = clipped
                .clip_rect
                .intersect(clipped.shape.visual_bounding_rect());
            assert!(!seen.is_positive() || bounds.expand(0.5).contains_rect(seen));
        }
        let listed = texts(windows, id);
        assert!(
            listed.iter().any(|(text, _)| text == "Deutsch"),
            "it is open: {listed:?}"
        );
    });
}

#[test]
fn the_outputs_calibration_takes_what_is_pasted_into_it_and_files_from_the_main_window_too() {
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, true);
            }
            let dir = tempfile::tempdir().expect("temp dir");
            let file = dir.path().join("one.txt");
            std::fs::write(&file, PROFILE).expect("written");
            let settings = bring_up(shell, windows, Pane::Settings);
            let id = bring_up(shell, windows, Pane::OutputCalibration);
            let paste = || Event::Paste(PROFILE.to_owned());
            let has_profile = |shell: &Shell<'_>| {
                let view = shell.rt.app.output_calibration_view().expect("open");
                view.profile_page
                    .is_some_and(|page| !page.name.is_empty() || page.changed)
            };
            windows.give(id, [paste()]);
            windows.frame(shell);
            assert!(!has_profile(shell), "not on this page");
            shell
                .rt
                .app
                .handle_output_calibration(OcAction::OpenProfile);
            windows.frame(shell);
            for other in [ROOT, settings] {
                windows.give(other, [paste()]);
                windows.frame(shell);
                assert!(!has_profile(shell));
            }
            windows.drop_file(settings, &file);
            windows.frame(shell);
            assert!(shell.profile_reader.is_none() && !has_profile(shell));
            windows.give(id, [paste()]);
            windows.frame(shell);
            assert!(has_profile(shell));
            for on in [id, ROOT] {
                app_without_profile(shell);
                windows.frame(shell);
                assert!(!has_profile(shell));
                windows.drop_file(on, &file);
                windows.frame(shell);
                for _ in 0..500 {
                    if has_profile(shell) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                    windows.frame(shell);
                }
                assert!(has_profile(shell), "read from the file");
            }
            // And not while a question is over it.
            app_without_profile(shell);
            windows.frame(shell);
            bring_up(shell, windows, Pane::Question);
            windows.give(id, [paste()]);
            for on in [id, ROOT] {
                windows.drop_file(on, &file);
                windows.frame(shell);
                assert!(shell.profile_reader.is_none() && !has_profile(shell));
            }
        });
    }
}

fn app_without_profile(shell: &mut Shell<'_>) {
    let app = &mut shell.rt.app;
    app.handle_output_calibration(OcAction::RemoveProfile);
    app.handle_output_calibration(OcAction::OpenProfile);
    let view = app.output_calibration_view().expect("open");
    assert_eq!(view.page, OcPage::Profile);
}

#[test]
fn a_window_is_of_its_pages_size_and_of_the_main_windows_zoom() {
    with_devices(|shell, windows, _| {
        let id = bring_up(shell, windows, Pane::Calibration);
        let small = size(windows, id);
        let shown = shell.calibration.clone().expect("open");
        let result = CalibrationView {
            phase: CalibrationPhase::Result,
            ..shown.clone()
        };
        let large = result.window_size();
        assert!(large.y > small.y);
        windows.frame(&mut Showing(shell, result));
        assert_eq!(size(windows, id), large, "taller for the result");
        windows.frame(shell);
        assert_eq!(size(windows, id), small, "and back");
        let kept = || windows.window(id).expect("there").kept_in_sight;
        assert_eq!(kept(), [large.y], "once, with the size it grew to");
        windows.ctx.set_zoom_factor(1.5);
        // The shell itself would set the zoom back: nothing has made its window larger.
        for _ in 0..3 {
            windows.frame(&mut Showing(shell, shown.clone()));
        }
        assert_eq!(size(windows, id), (small * 1.5).round());
        assert_eq!(windows.created(), [id]);
        windows.take_commands(id);
        windows.frame(&mut Showing(shell, shown));
        assert_eq!(windows.take_commands(id), [], "asked for once");
    });
}

/// Its buttons are along the bottom, and it grows downwards, off the display if it was low on it.
#[test]
fn a_window_that_grew_is_kept_in_sight_and_one_that_did_so_minimised_once_it_is_back() {
    for twice in [false, true] {
        with_devices(|shell, windows, _| {
            if twice {
                draw_twice(windows, true);
            }
            let id = bring_up(shell, windows, Pane::Calibration);
            let kept = || windows.window(id).expect("there").kept_in_sight;
            assert!(kept().is_empty(), "put in its place as it was made");
            let shown = shell.calibration.clone().expect("open");
            let result = CalibrationView {
                phase: CalibrationPhase::Result,
                ..shown.clone()
            };
            let large = result.window_size().y;
            shell.minimised = true;
            windows.frame(&mut Showing(shell, result.clone()));
            windows.frame(&mut Showing(shell, result.clone()));
            assert!(kept().is_empty(), "it is nowhere");
            shell.minimised = false;
            for _ in 0..3 {
                windows.frame(&mut Showing(shell, result.clone()));
            }
            assert_eq!(kept(), [large]);
            windows.frame(&mut Showing(shell, shown));
            windows.frame(&mut Showing(shell, result));
            assert_eq!(kept(), [large, large], "each time it grows");
        });
    }
}

/// The shell with nothing but the microphone's calibration, which has come to this.
struct Showing<'s, 'a>(&'s mut Shell<'a>, CalibrationView);

impl eframe::App for Showing<'_, '_> {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let palette = self.0.applied_palette;
        self.0.begin_windows(&ctx);
        self.0.calibration = Some(self.1.clone());
        self.0.show_calibration(&ctx, ui, palette);
        self.0.settle_windows(ui);
    }
}

#[test]
fn where_no_window_can_be_had_each_dialog_is_drawn_inside_the_main_one_and_closes_there() {
    for refuses_to in ["open", "be taken in"] {
        for pane in ALONE {
            with_devices(|shell, windows, _| {
                shell.rt.app.state.view = ViewMode::Lite;
                windows.frame(shell);
                windows.frame(shell);
                let lite = size(windows, ROOT);
                if refuses_to == "open" {
                    windows.opens.set(false);
                } else {
                    windows.adopts.set(false);
                }
                if pane == Pane::Changelog {
                    // It is only ever opened from there, and the window has grown by then.
                    open(shell, Pane::Settings);
                }
                open(shell, pane);
                for _ in 0..4 {
                    windows.frame(shell);
                }
                assert!(windows.children().is_empty() && shell.is_open(pane));
                assert!(size(windows, ROOT).y > lite.y, "{pane:?}: it grows for it");
                windows.give(ROOT, [key(Key::Escape)]);
                windows.frame(shell);
                assert!(!shell.is_open(pane), "{pane:?}");
                shell.settings = None;
                for _ in 0..3 {
                    windows.frame(shell);
                }
                assert_eq!(size(windows, ROOT), lite, "{pane:?}");
                assert!(!shell.rt.app.calibration_open());
                assert!(!shell.rt.app.output_calibration_open());
            });
        }
    }
}

/// A question's window refused with a wizard's sound playing under it: all of it goes on inside,
/// with nothing held, and closing it there stops it.
#[test]
fn a_window_refused_over_a_wizard_brings_it_back_inside_and_leaves_nothing_held() {
    with_devices(|shell, windows, _| {
        bring_up(shell, windows, Pane::Settings);
        let id = bring_up(shell, windows, Pane::OutputCalibration);
        on_a_profile(shell, windows);
        let hold = text(windows, id, output_calibration::HOLD_TO_COMPARE);
        press(shell, windows, id, hold);
        windows.frame(shell);
        assert_eq!(comparing(shell), Some(true));
        windows.opens.set(false);
        open(shell, Pane::Question);
        for _ in 0..3 {
            windows.frame(shell);
        }
        assert!(windows.children().is_empty());
        assert_eq!(comparing(shell), Some(false));
        for left in [Pane::OutputCalibration, Pane::Settings] {
            assert!(shell.is_open(left));
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            windows.frame(shell);
        }
        assert!(shell.confirm.is_none() && !shell.rt.app.output_calibration_open());
    });
}

/// Settings from the tray or `--show`, whatever the main window is then.
#[cfg(windows)]
#[test]
fn settings_asked_for_while_the_main_window_is_minimised_come_up_with_it_and_stay_as_they_were() {
    with_devices(|shell, windows, _| {
        windows.minimise(ROOT, true);
        windows.frame(shell);
        open(shell, Pane::Settings);
        windows.frame(shell);
        assert!(windows.children().is_empty() && shell.settings.is_some());
        windows.minimise(ROOT, false);
        windows.frame(shell);
        windows.frame(shell);
        let id = own(shell, Pane::Settings);
        assert!(windows.window(id).expect("there").visible);
        shell.settings.as_mut().expect("open").tab = SettingsTab::Appearance;
        windows.minimise(ROOT, true);
        for _ in 0..3 {
            windows.frame(shell);
        }
        windows.minimise(ROOT, false);
        for _ in 0..2 {
            windows.frame(shell);
        }
        let tab = shell.settings.as_ref().map(|it| it.tab);
        assert_eq!(tab, Some(SettingsTab::Appearance));
        assert_eq!(windows.created(), [id]);
    });
}

/// The tray's Settings with the main window minimised under a question: it is told to come back and
/// drawn in the same frame, before it does, since eframe draws a minimised window that has another.
#[cfg(windows)]
#[test]
fn settings_asked_for_with_the_minimised_window_and_a_question_wait_for_it_to_be_back() {
    with_devices(|shell, windows, _| {
        let question = bring_up(shell, windows, Pane::Question);
        windows.minimise(ROOT, true);
        windows.frame(shell);
        windows.frame(shell);
        let (tray, commands) = crossbeam_channel::unbounded();
        shell.rt.tray_rx = commands;
        (tray.send(crossfx_app::tray::TrayCommand::OpenSettings)).expect("heard");
        windows.frame(shell);
        assert!(!shell.minimised && shell.settings.is_some());
        assert_eq!(windows.children(), [question], "it was minimised so far");
        assert_eq!(windows.next_frame(), Duration::ZERO);
        windows.frame(shell);
        let settings = own(shell, Pane::Settings);
        let window = |id| windows.window(id).expect("there");
        assert!(window(settings).visible);
        assert_eq!(window(question).owner, Some(settings));
    });
}

#[test]
fn nothing_asks_for_frames_while_the_dialogs_only_stand_there() {
    let still = |shell: &mut Shell<'_>, windows: &Windows, which: &str| {
        for _ in 0..30 {
            windows.frame(shell);
        }
        for _ in 0..3 {
            windows.frame(shell);
            let next = windows.next_frame();
            assert!(next >= Duration::from_millis(400), "{which}: in {next:?}");
        }
    };
    with_devices(|shell, windows, _| {
        still(shell, windows, "the main window");
        for pane in ALONE {
            bring_up(shell, windows, pane);
            still(shell, windows, &format!("{pane:?}"));
        }
        on_a_profile(shell, windows);
        bring_up(shell, windows, Pane::Question);
        still(shell, windows, "a question");
        windows.focus(None);
        still(shell, windows, "another program in front");
    });
}

#[test]
fn the_visualizer_moves_and_a_theme_is_tried_on_in_the_main_window_under_settings() {
    with_devices(|shell, windows, engine| {
        let id = bring_up(shell, windows, Pane::Settings);
        for _ in 0..5 {
            windows.frame(shell);
        }
        let main = || format!("{:?}", windows.window(ROOT).expect("there").shapes);
        let still = main();
        let meters = Meters {
            spectrum: [0.8; crossfx_core::NUM_SPECTRUM_BARS],
            active: true,
            processed_samples: 48_000,
            ..Meters::default()
        };
        engine.set_meters(DeviceDirection::Output, meters);
        shell.rt.app.state.power = true;
        let mut moved = false;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(20));
            windows.frame(shell);
            moved |= main() != still;
        }
        assert!(moved);

        let settings = shell.settings.as_mut().expect("open");
        settings.tab = SettingsTab::Appearance;
        windows.frame(shell);
        let fill = || windows.ctx.style_of(egui::Theme::Dark).visuals.panel_fill;
        let (dark, passes) = (fill(), windows.ctx.cumulative_pass_nr());
        let was = shell.applied_palette;
        shell.rt.app.handle(&[crossfx_ui::UiAction::ToggleTheme]);
        windows.frame(shell);
        assert!(shell.applied_palette != was, "{dark:?}");
        assert_eq!(
            windows.ctx.cumulative_pass_nr() - passes,
            2,
            "what was laid out with the fonts that go is drawn again"
        );
        assert!(shell.settings.is_some() && windows.window(id).is_some());
    });
}
