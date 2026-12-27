//! What the program needs of the window toolkit and builds without: cargo features, and calls the
//! compiler does not miss.

/// eframe 0.37 made the system clipboard a feature of its own, and CrossFX takes eframe without
/// its defaults. Without the feature egui keeps what is copied inside the program: «Скопировать
/// ссылку» said «Ссылка скопирована» over a clipboard it had not touched, and a text field took
/// nothing from other programs (live check, b9). No test may touch the real clipboard, so the
/// manifest is read.
#[test]
fn the_window_is_built_with_the_system_clipboard() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let manifest: toml::Table = std::fs::read_to_string(&path)
        .expect("the workspace's manifest")
        .parse()
        .expect("it is TOML");
    let features = manifest["workspace"]["dependencies"]["eframe"]["features"]
        .as_array()
        .expect("eframe's features");
    for feature in ["clipboard", "glow", "wayland", "x11"] {
        assert!(
            features.iter().any(|name| name.as_str() == Some(feature)),
            "eframe without `{feature}`: {features:?}"
        );
    }
}

/// Every `.rs` file under `dir`, with its text.
fn sources(dir: &std::path::Path, found: &mut Vec<(std::path::PathBuf, String)>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            found.push((path, text));
        }
    }
}

/// On Windows every window CrossFX makes gives up the shadow, the border line and the rounding
/// Windows 11 draws round it, and nothing asks for them again: egui-winit puts the shadow back at
/// each `ViewportCommand::Decorations`. The main window does at `win::frame::plain_edges`; the
/// dialogs' are all made in one place, `Shell::show_window`, which has `win::dialog::adopt` do it.
#[test]
fn windows_draws_no_edges_of_its_own_round_the_window() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["crossfx-app", "crossfx-ui"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    let mut windows = 0;
    let mut dialogs = Vec::new();
    for (path, text) in &files {
        let code = || {
            text.lines()
                .filter(|line| !line.trim_start().starts_with("//"))
        };
        assert!(
            !code().any(|line| line.contains("ViewportCommand::Decorations")),
            "{} brings the shadow back",
            path.display()
        );
        let made = code()
            .filter(|line| line.contains("eframe::run_native("))
            .count();
        let plain = code()
            .filter(|line| line.contains("win::frame::plain_edges("))
            .count();
        assert_eq!(made, plain, "{}: a window with edges", path.display());
        windows += made;
        // The tests', in modules at a file's end and in `test_windows.rs`, are on no screen.
        let shows = code()
            .take_while(|line| !(line.starts_with("mod ") && line.ends_with('{')))
            .any(|line| line.contains(".show_viewport_"));
        if shows && !path.ends_with("test_windows.rs") {
            dialogs.push(path);
        }
    }
    assert_eq!(windows, 1, "CrossFX has one main window");
    let [path] = dialogs[..] else {
        panic!("windows are made in {dialogs:?}");
    };
    assert!(path.ends_with("own_windows.rs"));
    let (_, text) = files.iter().find(|(file, _)| file == path).expect("it");
    assert!(text.contains("system.adopt(id,") && text.contains("win::dialog::adopt("));
}

/// With a dialog open, eframe's loop ends with the main window and most of the dialogs still on the
/// screen (`win::dispatch_posted_messages`, tried on real windows in `win/frame.rs`). They go before
/// anything that takes time, and before a failed run returns.
#[test]
fn the_windows_go_as_soon_as_eframe_returns() {
    let main = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs");
    let text = std::fs::read_to_string(main).expect("a source file");
    let after = text.split_once("eframe::run_native(").expect("its call").1;
    let at = |call| {
        let found = after.find(call);
        found.unwrap_or_else(|| panic!("no {call} after eframe's window"))
    };
    let gone = at("crossfx_app::win::dispatch_posted_messages();");
    assert!(gone < at("self.app.set_window_shown(false);") && gone < at("run?;"));
}

/// Where the main window opens is the system's to choose, each time: CrossFX keeps no place of it
/// and puts it nowhere. A dialog's is put over it once, as it opens (`win::dialog::adopt`), and is
/// the user's to move from there, but for one that grows off its display (`keep_in_sight`). The band
/// of the main window's shadow made it larger than what shows of it (I-11); a place kept or set
/// would have to be that of the visible part, or the window would creep by the band's width at each
/// start.
#[test]
fn crossfx_neither_keeps_nor_sets_the_place_of_its_main_window() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["crossfx-app", "crossfx-ui"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    for (path, text) in &files {
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            for placing in [
                "ViewportCommand::OuterPosition",
                ".with_position(",
                "persist_window: true",
                "set_outer_position(",
            ] {
                assert!(!line.contains(placing), "{}: {line}", path.display());
            }
            // Windows' own way: a dialog's window, and never the main one.
            assert!(
                !line.contains("SetWindowPos(") || path.ends_with("dialog.rs"),
                "{}: {line}",
                path.display()
            );
        }
    }
}
