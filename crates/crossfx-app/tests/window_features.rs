//! The window toolkit's cargo features the program cannot do without but builds without.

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
