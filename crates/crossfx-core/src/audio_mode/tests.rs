//! The `audio_mode` key: its values, the lenient read that keeps what it cannot understand, the
//! write rule and 1.0's files (the selector design §7.7, K2; T-A6's settings rows).

use super::AudioMode;
use crate::Settings;

/// What a save writes for `settings`: the sanitised file text, as [`Settings::save_to`] writes it.
fn written(settings: &Settings) -> String {
    let mut checked = settings.clone();
    checked.sanitise();
    toml::to_string_pretty(&checked).expect("serialise")
}

/// `text` loaded as a file on disk, and whether the file was moved aside.
fn load_text(text: &str) -> (Settings, bool) {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, text).expect("write");
    let loaded = Settings::load_from(&path);
    (loaded, Settings::bad_path(&path).exists())
}

/// The `audio_mode` lines of `text`.
fn mode_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.split(" = ").next() == Some("audio_mode"))
        .collect()
}

#[test]
fn the_five_values_are_spelled_as_the_design_writes_them() {
    let keys: Vec<&str> = AudioMode::KNOWN.iter().map(AudioMode::key).collect();
    assert_eq!(
        keys,
        ["auto", "apo", "cable", "fxsound-crossfx", "fxsound-other"]
    );
    for mode in AudioMode::KNOWN {
        assert_eq!(AudioMode::parse(mode.key()), Some(mode.clone()));
        assert_eq!(
            AudioMode::parse(&mode.key().to_uppercase()),
            Some(mode.clone())
        );
        assert_eq!(mode.to_string(), mode.key());
        assert_eq!(mode.chosen(), mode, "a known mode is its own choice");
    }
    assert_eq!(AudioMode::parse("  Cable "), Some(AudioMode::Cable));
    for unknown in [
        "",
        "fxsound",
        "driver",
        "apo2",
        "fxsound_crossfx",
        "automatic",
    ] {
        assert_eq!(AudioMode::parse(unknown), None, "{unknown:?}");
    }
    assert_eq!(AudioMode::default(), AudioMode::Auto);
    assert!(AudioMode::Auto.is_auto() && !AudioMode::Other("auto2".into()).is_auto());
}

#[test]
fn a_1_0_file_chooses_automatically_and_writes_no_key() {
    let (loaded, moved) = load_text(
        "power = true\noutput_preset = \"Rock\"\nwindows_microphone = true\ninput_enabled = true\n",
    );
    assert!(!moved);
    assert_eq!(loaded.audio_mode, AudioMode::Auto);
    assert!(loaded.extra.is_empty());
    assert!(mode_lines(&written(&loaded)).is_empty());
    // No pinning of the cable for a 1.0 file (АПО-8): nothing in it says "cable".
    assert_eq!(loaded.audio_mode.chosen(), AudioMode::Auto);
    assert_eq!(Settings::default().audio_mode, AudioMode::Auto);
    assert!(mode_lines(&written(&Settings::default())).is_empty());
}

#[test]
fn every_known_value_but_auto_is_written_and_read_back() {
    for mode in AudioMode::KNOWN {
        let settings = Settings {
            audio_mode: mode.clone(),
            ..Settings::default()
        };
        let text = written(&settings);
        let lines = mode_lines(&text);
        if mode.is_auto() {
            assert!(lines.is_empty(), "{text}");
        } else {
            assert_eq!(
                lines,
                [format!("audio_mode = \"{}\"", mode.key())],
                "{text}"
            );
        }
        let (loaded, moved) = load_text(&text);
        assert!(!moved);
        assert_eq!(loaded.audio_mode, mode);
    }
}

#[test]
fn apo_is_known_and_kept_so_1_2_0_needs_no_migration() {
    let (loaded, moved) = load_text("audio_mode = \"apo\"\n");
    assert!(!moved);
    assert_eq!(
        loaded.audio_mode,
        AudioMode::Apo,
        "a known value, not Other"
    );
    assert!(loaded.extra.is_empty(), "the field, not an unknown key");
    // The choice stays the APO: that it cannot run in 1.1.0 is the resolver's to say.
    assert_eq!(loaded.audio_mode.chosen(), AudioMode::Apo);
    assert_eq!(mode_lines(&written(&loaded)), ["audio_mode = \"apo\""]);
}

#[test]
fn an_unknown_string_runs_as_auto_and_is_written_back_verbatim() {
    for raw in ["apo-v2", "Something New", "", "fxsound-crossfx-arm64"] {
        let text = format!("output_preset = \"Rock\"\naudio_mode = {raw:?}\n");
        let (loaded, moved) = load_text(&text);
        assert!(!moved, "never .bad: {raw:?}");
        assert_eq!(loaded.output_preset, "Rock", "the rest of the file is read");
        assert_eq!(loaded.audio_mode, AudioMode::Other(raw.to_owned()));
        assert_eq!(loaded.audio_mode.chosen(), AudioMode::Auto);
        assert!(loaded.extra.is_empty());
        assert_eq!(
            mode_lines(&written(&loaded)),
            [format!("audio_mode = {raw:?}")],
            "kept verbatim for the later version that wrote it"
        );
    }
}

#[test]
fn a_known_value_in_another_case_is_read_as_that_value() {
    let (loaded, moved) = load_text("audio_mode = \" FxSound-Other \"\n");
    assert!(!moved);
    assert_eq!(loaded.audio_mode, AudioMode::FxsoundOther);
    assert_eq!(
        mode_lines(&written(&loaded)),
        ["audio_mode = \"fxsound-other\""]
    );
}

#[test]
fn a_value_that_is_not_a_string_is_auto_and_dropped_never_bad() {
    for raw in ["3", "true", "[\"cable\"]", "{ mode = \"cable\" }", "2.5"] {
        let text = format!("output_preset = \"Rock\"\naudio_mode = {raw}\n");
        let (loaded, moved) = load_text(&text);
        assert!(!moved, "never .bad: {raw}");
        assert_eq!(loaded.output_preset, "Rock");
        assert_eq!(loaded.audio_mode, AudioMode::Auto, "{raw}");
        assert!(loaded.extra.is_empty());
        assert!(mode_lines(&written(&loaded)).is_empty(), "{raw}");
    }
}

#[test]
fn the_key_survives_beside_unknown_keys_and_on_any_platform() {
    // A later version's file: its own keys and a mode this one does not know survive a save.
    let (loaded, moved) =
        load_text("audio_mode = \"apo-composite\"\nsome_future_key = 7\npower = false\n");
    assert!(!moved);
    assert_eq!(
        loaded.audio_mode,
        AudioMode::Other("apo-composite".to_owned())
    );
    assert_eq!(
        loaded.extra.get("some_future_key"),
        Some(&toml::Value::Integer(7))
    );
    let text = written(&loaded);
    assert_eq!(mode_lines(&text), ["audio_mode = \"apo-composite\""]);
    assert!(text.contains("some_future_key = 7"), "{text}");
}

/// The `audio_mode_notice` lines of `text`.
fn notice_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.split(" = ").next() == Some("audio_mode_notice"))
        .collect()
}

#[test]
fn notice_a9s_record_is_absent_in_a_1_0_file_and_decided_in_a_file_1_1_creates() {
    use super::UpgradeNotice;
    // A 1.0 file has no key: A9 is still to be decided (T-A6, D34).
    let (one_zero, moved) = load_text("power = true\noutput_preset = \"Rock\"\n");
    assert!(!moved);
    assert_eq!(one_zero.audio_mode_notice, None);
    assert!(
        notice_lines(&written(&one_zero)).is_empty(),
        "nothing written while undecided"
    );

    // A file 1.1 creates — none was found — has it decided, on the platform with sound modes.
    let dir = tempfile::tempdir().expect("a scratch directory");
    let missing = Settings::load_from(&dir.path().join("settings.toml"));
    assert_eq!(
        missing.audio_mode_notice.is_some(),
        crate::PLATFORM.audio_modes,
        "a new file never sees A9"
    );
    let windows = Settings::created(crate::Platform::WINDOWS);
    assert_eq!(windows.audio_mode_notice, Some(UpgradeNotice::Checked));
    assert_eq!(
        notice_lines(&written(&windows)),
        ["audio_mode_notice = \"checked\""]
    );
    assert_eq!(
        Settings::created(crate::Platform::LINUX).audio_mode_notice,
        None
    );

    // A file that could not be read (pa4) is never taken for a 1.0 one: what it said is not
    // known, so A9 is not decided on it. A file that does not parse is moved aside, and the one
    // written in its place is a file 1.1 creates; a directory in the file's place is no file.
    let (unreadable, moved) = load_text("power = [unclosed\n");
    assert!(moved, "a file that does not parse is moved aside");
    assert_eq!(
        unreadable.audio_mode_notice,
        Settings::created(crate::PLATFORM).audio_mode_notice,
        "no A9 on a file nobody read"
    );
    let dir = tempfile::tempdir().expect("a scratch directory");
    let folder = dir.path().join("settings.toml");
    std::fs::create_dir(&folder).expect("a directory in the file's place");
    assert_eq!(
        Settings::load_from(&folder).audio_mode_notice,
        Settings::created(crate::PLATFORM).audio_mode_notice
    );

    // Each value read back as written; a later version's word kept verbatim; never `.bad`.
    for (text, want) in [
        ("audio_mode_notice = \"checked\"\n", UpgradeNotice::Checked),
        ("audio_mode_notice = \"shown\"\n", UpgradeNotice::Shown),
        (
            "audio_mode_notice = \"asked-later\"\n",
            UpgradeNotice::Other("asked-later".into()),
        ),
        ("audio_mode_notice = 3\n", UpgradeNotice::Checked),
        ("audio_mode_notice = [\"x\"]\n", UpgradeNotice::Checked),
    ] {
        let (loaded, moved) = load_text(text);
        assert!(!moved, "{text:?} moved the file aside");
        assert_eq!(loaded.audio_mode_notice.as_ref(), Some(&want), "{text:?}");
        assert_eq!(
            notice_lines(&written(&loaded)),
            [format!("audio_mode_notice = \"{}\"", want.key()).as_str()],
            "{text:?}"
        );
    }
}

#[test]
fn the_drivers_keys_read_leniently_and_are_written_only_when_set() {
    // W7: `known_processors` (notice N10's answers) and `fxvad_restart_seen` (R11's mark). A 1.0
    // file has neither; a value of another kind costs that key only, never the file.
    let (loaded, moved) = load_text("power = true\n");
    assert!(!moved);
    assert!(loaded.known_processors.is_empty());
    assert_eq!(loaded.fxvad_restart_seen, None);
    let text = written(&loaded);
    assert!(
        !text.contains("known_processors") && !text.contains("fxvad_restart_seen"),
        "{text}"
    );

    let (loaded, moved) = load_text(
        "known_processors = [\"Sonvect.exe\", 7, \"  \", \" Other.exe \"]\n\
         fxvad_restart_seen = \"2026-11-30T12:00:00.0000000Z\"\n",
    );
    assert!(!moved);
    assert_eq!(loaded.known_processors, ["Sonvect.exe", "Other.exe"]);
    assert_eq!(
        loaded.fxvad_restart_seen.as_deref(),
        Some("2026-11-30T12:00:00.0000000Z")
    );
    let text = written(&loaded);
    assert!(text.contains("known_processors = ["), "{text}");
    assert!(
        text.contains("fxvad_restart_seen = \"2026-11-30T12:00:00.0000000Z\""),
        "{text}"
    );

    let (loaded, moved) = load_text(
        "output_preset = \"Jazz\"\nknown_processors = \"Sonvect.exe\"\nfxvad_restart_seen = 5\n",
    );
    assert!(!moved, "a wrong kind of value never moves the file aside");
    assert_eq!(loaded.output_preset, "Jazz");
    assert!(loaded.known_processors.is_empty());
    assert_eq!(loaded.fxvad_restart_seen, None);

    // N6's toast, once (pb16): absent and false alike are not written; true is; another kind is
    // false and costs nothing else.
    assert!(!load_text("power = true\n").0.original_fxsound_toasted);
    let (loaded, moved) = load_text("original_fxsound_toasted = true\n");
    assert!(!moved);
    assert!(loaded.original_fxsound_toasted);
    assert!(written(&loaded).contains("original_fxsound_toasted = true"));
    let (loaded, moved) =
        load_text("output_preset = \"Jazz\"\noriginal_fxsound_toasted = \"yes\"\n");
    assert!(!moved);
    assert_eq!(loaded.output_preset, "Jazz");
    assert!(!loaded.original_fxsound_toasted);
    assert!(!written(&loaded).contains("original_fxsound_toasted"));
}
