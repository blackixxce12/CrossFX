//! The speed fields of `settings.toml` ([`crate::Settings`]): defaults, the write rules, lenient
//! reading, compatibility with 1.0, and the hidden helper (design §5.1, §8.1 "core").

use serde::{Deserialize, Serialize};

use crate::parity::{ParityClass, WindowsParity};
use crate::{ReverbStrength, Settings, SpeedMode, SpeedRates};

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

const SPEED_KEYS: [&str; 7] = [
    "speed_modes_off",
    "speed_mode_remember",
    "speed_mode",
    "speed_rate_slowed",
    "speed_rate_speed",
    "speed_rate_slowed_reverb",
    "speed_reverb_strength",
];

/// The lines of `text` that set one of the speed keys.
fn speed_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| {
            SPEED_KEYS
                .iter()
                .any(|key| line.split(" = ").next() == Some(*key))
        })
        .collect()
}

#[test]
fn the_speed_settings_default_to_the_owners_values_and_write_nothing() {
    let s = Settings::default();
    assert!(!s.speed_modes_off, "visible to everyone (9.15 b)");
    assert!(!s.speed_mode_remember, "off by default (9.5)");
    assert_eq!(s.speed_mode, SpeedMode::Original);
    assert_eq!(s.speed_rate_slowed, 0.85);
    assert_eq!(s.speed_rate_speed, 1.25);
    assert_eq!(s.speed_rate_slowed_reverb, 0.85);
    assert_eq!(s.speed_reverb_strength, 50);
    assert_eq!(s.reverb_strength(), ReverbStrength::DEFAULT);
    assert_eq!(s.speed_rates(), SpeedRates::default());
    assert_eq!(s.speed_reverb_config, crate::ReverbConfig::default());
    assert!(s.speed_reverb_config.is_default());
    let text = written(&s);
    assert!(speed_lines(&text).is_empty(), "{text}");
    assert!(!text.contains("speed_reverb_config"), "{text}");
    assert_eq!(s.mode_reverb(), crate::ModeReverb::DEFAULT_HALL);
}

#[test]
fn the_reverb_config_round_trips_only_when_changed_and_keeps_old_files_reading_as_hall() {
    let custom = crate::ReverbConfig {
        algorithm: crate::ReverbAlgorithm::Cathedral,
        rt60_s: 4.0,
        pre_delay_ms: 70.0,
        damping_hz: 5_000.0,
        hp_hz: 110.0,
        lp_hz: 10_000.0,
        stereo_width: 1.3,
    };
    let mut s = Settings::default();
    assert!(s.set_reverb_config(custom));
    assert!(!s.set_reverb_config(custom.sanitised()), "same again");
    let text = written(&s);
    assert!(text.contains("[speed_reverb_config]"), "{text}");
    let (loaded, moved) = load_text(&text);
    assert!(!moved);
    assert_eq!(loaded.speed_reverb_config, custom);
    assert_eq!(
        loaded.mode_reverb(),
        custom.to_mode_reverb(loaded.speed_reverb_strength)
    );
    assert!(matches!(
        loaded.mode_reverb(),
        crate::ModeReverb::Custom(params)
            if params.algorithm == crate::ReverbAlgorithm::Cathedral
    ));
    // The default Hall remains the legacy variant, unchanged.
    let mut hall = Settings::default();
    assert!(hall.set_reverb_config(crate::ReverbConfig {
        lp_hz: 12_000.0,
        ..crate::ReverbConfig::default()
    }));
    assert!(matches!(
        hall.mode_reverb(),
        crate::ModeReverb::Custom(params) if params.algorithm == crate::ReverbAlgorithm::Hall
    ));
    hall.set_reverb_config(crate::ReverbConfig::default());
    assert_eq!(hall.mode_reverb(), crate::ModeReverb::DEFAULT_HALL);

    // 1.1 reads the unknown key into its flattened extra table and writes it back.
    #[derive(Serialize, Deserialize)]
    struct OneOne {
        #[serde(flatten)]
        extra: toml::Table,
    }
    let old: OneOne = toml::from_str(&text).expect("1.1 reads it");
    assert!(old.extra.contains_key("speed_reverb_config"));
    let resaved = toml::to_string_pretty(&old).expect("1.1 writes it");
    let (back, moved) = load_text(&resaved);
    assert!(!moved);
    assert_eq!(back.speed_reverb_config, custom);
}

#[test]
fn one_bad_reverb_config_field_never_costs_the_rest_of_the_file() {
    for (text, algorithm, rt60, pre, hp) in [
        (
            "speed_reverb_config = { algorithm = \"room\", rt60_s = 0.9, pre_delay_ms = 12.0 }\n",
            crate::ReverbAlgorithm::Room,
            0.9,
            12.0,
            crate::ReverbConfig::for_algorithm(crate::ReverbAlgorithm::Room).hp_hz,
        ),
        (
            "speed_reverb_config = { algorithm = \"plate\", rt60_s = \"loud\", damping_hz = 9000.0 }\n",
            crate::ReverbAlgorithm::Plate,
            crate::ReverbConfig::for_algorithm(crate::ReverbAlgorithm::Plate).rt60_s,
            crate::ReverbConfig::for_algorithm(crate::ReverbAlgorithm::Plate).pre_delay_ms,
            crate::ReverbConfig::for_algorithm(crate::ReverbAlgorithm::Plate).hp_hz,
        ),
        (
            "speed_reverb_config = \"not a table\"\n",
            crate::ReverbAlgorithm::Hall,
            crate::ReverbConfig::default().rt60_s,
            crate::ReverbConfig::default().pre_delay_ms,
            crate::ReverbConfig::default().hp_hz,
        ),
        (
            "speed_reverb_config = { algorithm = 7, rt60_s = 1.5 }\n",
            crate::ReverbAlgorithm::Hall,
            1.5,
            crate::ReverbConfig::default().pre_delay_ms,
            crate::ReverbConfig::default().hp_hz,
        ),
        (
            "[speed_reverb_config]\nalgorithm = \"future_type\"\nrt60_s = 1.2\nlp_hz = 999999\n",
            crate::ReverbAlgorithm::Hall,
            1.2,
            crate::ReverbConfig::default().pre_delay_ms,
            crate::ReverbConfig::default().hp_hz,
        ),
    ] {
        let (loaded, moved) = load_text(&format!(
            "output_preset = \"Jazz\"\nlanguage = \"ru\"\nspeed_reverb_strength = 70\n{text}"
        ));
        assert!(!moved, "{text}: the file is kept");
        assert_eq!(loaded.output_preset, "Jazz", "{text}");
        assert_eq!(loaded.language, "ru", "{text}");
        assert_eq!(loaded.speed_reverb_strength, 70, "{text}");
        assert_eq!(loaded.speed_reverb_config.algorithm, algorithm, "{text}");
        assert!(
            (loaded.speed_reverb_config.rt60_s - rt60).abs() < 1e-4,
            "{text}: rt60 {}",
            loaded.speed_reverb_config.rt60_s
        );
        assert!(
            (loaded.speed_reverb_config.pre_delay_ms - pre).abs() < 1e-4,
            "{text}: pre {}",
            loaded.speed_reverb_config.pre_delay_ms
        );
        assert!(
            (loaded.speed_reverb_config.hp_hz - hp).abs() < 1e-4,
            "{text}: hp {}",
            loaded.speed_reverb_config.hp_hz
        );
        assert!(loaded.extra.is_empty(), "{text}: {:?}", loaded.extra);
    }
    // A valid later field survives a malformed earlier one, and out-of-range values clamp.
    let (loaded, moved) = load_text(
        "speed_reverb_config = { algorithm = \"cathedral\", rt60_s = \"x\", damping_hz = 4000.0, \
         hp_hz = 9999.0, lp_hz = 1000.0, stereo_width = 5.0 }\n",
    );
    assert!(!moved);
    let cfg = loaded.speed_reverb_config;
    assert_eq!(cfg.algorithm, crate::ReverbAlgorithm::Cathedral);
    assert_eq!(
        cfg.rt60_s,
        crate::ReverbConfig::for_algorithm(crate::ReverbAlgorithm::Cathedral).rt60_s
    );
    assert_eq!(cfg.damping_hz, 4000.0);
    assert_eq!(cfg.hp_hz, *crate::reverb::HIGH_PASS_RANGE_HZ.end());
    assert_eq!(cfg.lp_hz, *crate::reverb::LOW_PASS_RANGE_HZ.start());
    assert_eq!(cfg.stereo_width, *crate::reverb::STEREO_WIDTH_RANGE.end());
}

#[test]
fn a_1_0_file_loads_with_the_speed_defaults() {
    let (loaded, moved) = load_text(
        "power = true\noutput_preset = \"Rock\"\nlanguage = \"ru\"\nwindows_microphone = true\n",
    );
    assert!(!moved);
    assert_eq!(loaded.output_preset, "Rock");
    assert_eq!(loaded.speed_mode, SpeedMode::Original);
    assert_eq!(loaded.speed_rates(), SpeedRates::default());
    assert_eq!(loaded.speed_reverb_strength, 50);
    assert!(!loaded.speed_modes_off && !loaded.speed_mode_remember);
    assert!(loaded.extra.is_empty());
}

#[test]
fn each_speed_field_is_written_only_when_it_differs_from_its_default() {
    let one = |change: &dyn Fn(&mut Settings), expected: &[&str]| {
        let mut s = Settings::default();
        change(&mut s);
        let text = written(&s);
        assert_eq!(speed_lines(&text), expected, "{text}");
        let back: Settings = toml::from_str(&text).expect("parse");
        let mut sanitised = s.clone();
        sanitised.sanitise();
        assert_eq!(back, sanitised, "{expected:?}");
    };
    one(&|s| s.speed_modes_off = true, &["speed_modes_off = true"]);
    one(
        &|s| s.speed_mode_remember = true,
        &["speed_mode_remember = true"],
    );
    one(
        &|s| {
            s.speed_mode_remember = true;
            s.speed_mode = SpeedMode::SlowedReverb;
        },
        &[
            "speed_mode_remember = true",
            "speed_mode = \"slowed_reverb\"",
        ],
    );
    // The text pinned: no `f32` artefact such as 0.800000011920929.
    one(
        &|s| assert!(s.set_speed_rate(SpeedMode::Slowed, 0.8)),
        &["speed_rate_slowed = 0.8"],
    );
    one(
        &|s| assert!(s.set_speed_rate(SpeedMode::Speed, 1.3)),
        &["speed_rate_speed = 1.3"],
    );
    one(
        &|s| assert!(s.set_speed_rate(SpeedMode::SlowedReverb, 0.75)),
        &["speed_rate_slowed_reverb = 0.75"],
    );
    one(
        &|s| assert!(s.set_reverb_strength(70)),
        &["speed_reverb_strength = 70"],
    );
    // A rate computed the long way round still writes its shortest decimal.
    one(
        &|s| assert!(s.set_speed_rate(SpeedMode::Slowed, 0.1 + 0.73)),
        &["speed_rate_slowed = 0.83"],
    );
    // Back at a default: nothing written again.
    let mut s = Settings::default();
    assert!(s.set_speed_rate(SpeedMode::Speed, 1.3));
    assert!(s.set_speed_rate(SpeedMode::Speed, 1.25));
    assert!(s.set_reverb_strength(70));
    assert!(s.set_reverb_strength(50));
    assert!(!s.set_reverb_strength(52), "52 is 50 on the step");
    let text = written(&s);
    assert!(speed_lines(&text).is_empty(), "{text}");
}

#[test]
fn the_mode_is_written_only_while_remembered_and_read_only_while_remembering() {
    // Selected, not remembered: in memory, not in the file.
    let mut s = Settings {
        speed_mode: SpeedMode::Slowed,
        ..Settings::default()
    };
    assert!(speed_lines(&written(&s)).is_empty(), "{}", written(&s));
    assert_eq!(
        s.speed_mode,
        SpeedMode::Slowed,
        "a save never changes the mode in use"
    );

    // Remembered: written, and read back at the next start.
    s.speed_mode_remember = true;
    let text = written(&s);
    assert!(text.contains("speed_mode = \"slowed\"\n"), "{text}");
    let (loaded, moved) = load_text(&text);
    assert!(!moved);
    assert_eq!(loaded.speed_mode, SpeedMode::Slowed);

    // Normal chosen: the key goes.
    s.speed_mode = SpeedMode::Original;
    assert_eq!(
        speed_lines(&written(&s)),
        ["speed_mode_remember = true"],
        "{}",
        written(&s)
    );

    // Remembering turned off: the key goes at the next save, the mode in use stays.
    s.speed_mode = SpeedMode::Speed;
    s.speed_mode_remember = false;
    let text = written(&s);
    assert!(speed_lines(&text).is_empty(), "{text}");
    assert_eq!(s.speed_mode, SpeedMode::Speed);

    // A stored mode with remembering off (a hand edit) is ignored at load.
    let (loaded, moved) = load_text("speed_mode = \"speed\"\n");
    assert!(!moved);
    assert_eq!(loaded.speed_mode, SpeedMode::Original);
    let (loaded, _) = load_text("speed_mode = \"speed\"\nspeed_mode_remember = true\n");
    assert_eq!(loaded.speed_mode, SpeedMode::Speed);
}

#[test]
fn the_mode_reads_leniently_with_its_aliases_and_is_written_canonically() {
    for (value, mode) in [
        ("\"slowed-reverb\"", SpeedMode::SlowedReverb),
        ("\"slowed+reverb\"", SpeedMode::SlowedReverb),
        ("\"SPEED\"", SpeedMode::Speed),
        ("\"normal\"", SpeedMode::Original),
        ("\"turbo\"", SpeedMode::Original),
        ("3", SpeedMode::Original),
        ("{ a = 1 }", SpeedMode::Original),
    ] {
        let (loaded, moved) = load_text(&format!(
            "speed_mode_remember = true\nspeed_mode = {value}\nlanguage = \"ru\"\n"
        ));
        assert!(!moved, "{value}: the file is kept");
        assert_eq!(loaded.speed_mode, mode, "{value}");
        assert_eq!(loaded.language, "ru", "{value}: the other keys read");
        let text = written(&loaded);
        let mut expected = vec!["speed_mode_remember = true".to_owned()];
        if mode != SpeedMode::Original {
            expected.push(format!("speed_mode = \"{}\"", mode.key()));
        }
        assert_eq!(speed_lines(&text), expected, "{text}");
    }
}

#[test]
fn the_numbers_read_leniently_and_a_bad_one_costs_only_its_key() {
    for (line, slowed, strength) in [
        ("speed_rate_slowed = 0.8", 0.8, 50),
        ("speed_rate_slowed = 1", 0.95, 50),
        ("speed_rate_slowed = 0.2", 0.5, 50),
        ("speed_rate_slowed = 0.8349", 0.83, 50),
        ("speed_rate_slowed = nan", 0.85, 50),
        ("speed_rate_slowed = \"0.8\"", 0.85, 50),
        ("speed_rate_slowed = { x = 1 }", 0.85, 50),
        ("speed_rate_slowed = true", 0.85, 50),
        ("speed_reverb_strength = 70", 0.85, 70),
        ("speed_reverb_strength = 72.4", 0.85, 70),
        ("speed_reverb_strength = 3", 0.85, 10),
        ("speed_reverb_strength = 400", 0.85, 100),
        ("speed_reverb_strength = -20", 0.85, 10),
        ("speed_reverb_strength = \"strong\"", 0.85, 50),
        ("speed_reverb_strength = [1]", 0.85, 50),
    ] {
        let (loaded, moved) = load_text(&format!(
            "output_preset = \"Jazz\"\n{line}\nspeed_rate_speed = 1.4\n"
        ));
        assert!(!moved, "{line}: the file is kept");
        assert_eq!(loaded.output_preset, "Jazz", "{line}");
        assert_eq!(loaded.speed_rate_speed, 1.4, "{line}");
        assert_eq!(loaded.speed_rate_slowed, slowed, "{line}");
        assert_eq!(loaded.speed_reverb_strength, strength, "{line}");
        assert!(loaded.extra.is_empty(), "{line}: {:?}", loaded.extra);
    }
    for (line, speed) in [
        ("speed_rate_speed = 2", 1.5),
        ("speed_rate_speed = 1", 1.05),
        ("speed_rate_speed = 1.333", 1.33),
        ("speed_rate_speed = \"x\"", 1.25),
    ] {
        let (loaded, moved) = load_text(&format!("{line}\n"));
        assert!(!moved, "{line}");
        assert_eq!(loaded.speed_rate_speed, speed, "{line}");
    }
    for (line, rate) in [
        ("speed_rate_slowed_reverb = 0.7", 0.7),
        ("speed_rate_slowed_reverb = 0", 0.5),
        ("speed_rate_slowed_reverb = inf", 0.85),
    ] {
        let (loaded, moved) = load_text(&format!("{line}\n"));
        assert!(!moved, "{line}");
        assert_eq!(loaded.speed_rate_slowed_reverb, rate, "{line}");
    }
    for (line, off, remember) in [
        ("speed_modes_off = true", true, false),
        ("speed_modes_off = \"yes\"", false, false),
        ("speed_mode_remember = true", false, true),
        ("speed_mode_remember = 1", false, false),
    ] {
        let (loaded, moved) = load_text(&format!("{line}\nlanguage = \"de\"\n"));
        assert!(!moved, "{line}");
        assert_eq!(loaded.language, "de", "{line}");
        assert_eq!(
            (loaded.speed_modes_off, loaded.speed_mode_remember),
            (off, remember),
            "{line}"
        );
    }
}

#[test]
fn values_set_out_of_range_in_memory_are_snapped_before_they_are_written() {
    let s = Settings {
        speed_rate_slowed: 0.123,
        speed_rate_speed: f64::NAN,
        speed_rate_slowed_reverb: 0.871,
        speed_reverb_strength: 3,
        ..Settings::default()
    };
    assert_eq!(
        speed_lines(&written(&s)),
        [
            "speed_rate_slowed = 0.5",
            "speed_rate_slowed_reverb = 0.87",
            "speed_reverb_strength = 10",
        ]
    );
}

#[test]
fn a_1_1_file_round_trips_through_1_0s_extra() {
    // 1.0's `Settings` has none of these fields: they land in its flattened `extra` and are
    // written back by its saves. A struct of that shape stands in for it.
    #[derive(Serialize, Deserialize)]
    struct OneOh {
        #[serde(default)]
        language: String,
        #[serde(flatten)]
        extra: toml::Table,
    }
    let mut s = Settings {
        speed_modes_off: true,
        speed_mode_remember: true,
        speed_mode: SpeedMode::Speed,
        language: "ru".into(),
        ..Settings::default()
    };
    assert!(s.set_speed_rate(SpeedMode::Slowed, 0.8));
    assert!(s.set_speed_rate(SpeedMode::Speed, 1.3));
    assert!(s.set_speed_rate(SpeedMode::SlowedReverb, 0.75));
    assert!(s.set_reverb_strength(70));
    let text = written(&s);
    assert_eq!(speed_lines(&text).len(), SPEED_KEYS.len(), "{text}");
    let old: OneOh = toml::from_str(&text).expect("1.0 reads it");
    for key in SPEED_KEYS {
        assert!(old.extra.contains_key(key), "{key} not kept by 1.0");
    }
    let resaved = toml::to_string_pretty(&old).expect("1.0 writes it");
    let (back, moved) = load_text(&resaved);
    assert!(!moved);
    let mut expected = s.clone();
    expected.sanitise();
    assert_eq!(back, expected);
    assert!(
        back.extra.is_empty(),
        "every key known again: {:?}",
        back.extra
    );
}

#[test]
fn the_speed_modes_are_hidden_at_everything_or_by_the_switch() {
    let mut s = Settings::default();
    assert!(!s.speed_modes_hidden());
    for level in WindowsParity::ALL {
        s.windows_parity = level;
        for off in [false, true] {
            s.speed_modes_off = off;
            // Everything hides them, read as it runs: this version runs a stored `full` as
            // Interface and sound, which hides nothing.
            let by_level = level == WindowsParity::Full && level.offered();
            assert_eq!(
                s.speed_modes_hidden(),
                by_level || off,
                "{level:?} off {off}"
            );
            assert_eq!(level.speed_modes_hidden(), by_level, "{level:?}");
        }
    }
    assert_eq!(crate::parity::SPEED_MODES, ParityClass::Full);
    // Were Everything offered, it would hide them.
    assert!(WindowsParity::Full.changes(crate::parity::SPEED_MODES));
    assert!(!WindowsParity::Sound.changes(crate::parity::SPEED_MODES));
}

#[test]
fn the_effective_mode_is_normal_with_the_power_off_or_the_modes_hidden() {
    for mode in SpeedMode::ALL {
        for power in [false, true] {
            for off in [false, true] {
                let s = Settings {
                    speed_mode: mode,
                    power,
                    speed_modes_off: off,
                    ..Settings::default()
                };
                let expected = if power && !off {
                    mode
                } else {
                    SpeedMode::Original
                };
                assert_eq!(s.effective_speed_mode(), expected, "{mode:?} {power} {off}");
            }
        }
    }
}

/// Everything 1.3.0 adds, set.
fn with_the_additions() -> Settings {
    let mut s = Settings {
        speed_keep_pitch: true,
        speed_reverb_in_normal: true,
        speed_reverb_in_speed: true,
        ..Settings::default()
    };
    assert!(s.set_speed_wide_range(true));
    assert!(!s.set_speed_wide_range(true));
    assert!(s.set_speed_rate(SpeedMode::Speed, 3.0));
    let site = crate::site_rules::normalise_site("youtube.com").expect("a site");
    s.speed_site_rules
        .add(crate::SiteRule::new(&site, SpeedMode::Speed, None))
        .expect("added");
    s.page_tools.use_suggested_keys();
    // As a load leaves it (the platform's own settings settle with it).
    s.sanitise();
    s
}

#[test]
fn the_additions_of_1_3_are_off_by_default_and_written_only_when_set() {
    const KEYS: [&str; 6] = [
        "speed_keep_pitch",
        "speed_wide_range",
        "speed_reverb_in_normal",
        "speed_reverb_in_speed",
        "speed_site_rules",
        "page_tools",
    ];
    let text = written(&Settings::default());
    let table: toml::Table = text.parse().expect("toml");
    for key in KEYS {
        assert!(!table.contains_key(key), "{key}: {text}");
    }
    let s = with_the_additions();
    let text = written(&s);
    let table: toml::Table = text.parse().expect("toml");
    for key in KEYS {
        assert!(table.contains_key(key), "{key}: {text}");
    }
    let (back, moved) = load_text(&text);
    assert!(!moved);
    assert_eq!(back, s);
    assert!(back.extra.is_empty(), "{:?}", back.extra);

    // A value that is none costs its key only.
    let (odd, moved) = load_text(
        "speed_keep_pitch = 1\nspeed_wide_range = \"yes\"\nspeed_reverb_in_normal = []\n\
         speed_reverb_in_speed = {}\nspeed_rate_slowed = 0.8\n",
    );
    assert!(!moved);
    let mut expected = Settings {
        speed_rate_slowed: 0.8,
        ..Settings::default()
    };
    expected.sanitise();
    assert_eq!(odd, expected);
}

#[test]
fn the_wide_range_decides_what_a_rate_in_the_file_comes_to() {
    let file = "speed_rate_speed = 3.0\nspeed_rate_slowed = 0.3\n";
    let (narrow, _) = load_text(file);
    assert_eq!(narrow.speed_rate_speed, 1.5);
    assert_eq!(narrow.speed_rate_slowed, 0.5);
    let (mut wide, _) = load_text(&format!("speed_wide_range = true\n{file}"));
    assert_eq!(wide.speed_rate_speed, 3.0);
    assert_eq!(wide.speed_rate_slowed, 0.3);
    assert!(wide.set_speed_wide_range(false), "off: at once");
    assert_eq!(wide.speed_rate_speed, 1.5);
    assert_eq!(wide.speed_rate_slowed, 0.5);
}

#[test]
fn the_reverb_joins_normal_and_speed_only_when_asked() {
    let mut s = Settings::default();
    let has = |s: &Settings| SpeedMode::ALL.map(|mode| s.mode_has_reverb(mode));
    assert_eq!(has(&s), [false, false, false, true]);
    assert!(!s.speed_reverb_wanted());
    s.speed_reverb_in_normal = true;
    assert_eq!(has(&s), [true, false, false, true]);
    assert!(s.speed_reverb_wanted());
    s.speed_reverb_in_normal = false;
    s.speed_reverb_in_speed = true;
    assert_eq!(has(&s), [false, false, true, true]);
    assert!(!s.speed_reverb_wanted(), "the mode in effect is Normal");
    let site = crate::site_rules::normalise_site("a.example").expect("a site");
    s.speed_site_rules
        .add(crate::SiteRule::new(&site, SpeedMode::Speed, None))
        .expect("added");
    assert!(s.speed_reverb_wanted(), "a rule asks for it");
    s.power = false;
    assert!(!s.speed_reverb_wanted());
}

#[test]
fn the_rules_resolve_to_the_modes_own_speed_or_theirs_and_rest_with_the_modes() {
    let mut s = with_the_additions();
    let site = |text| crate::site_rules::normalise_site(text).expect("a site");
    for (name, mode, rate) in [
        ("a.example", SpeedMode::Slowed, Some(0.3)),
        ("b.example", SpeedMode::Original, None),
    ] {
        s.speed_site_rules
            .add(crate::SiteRule::new(&site(name), mode, rate))
            .expect("added");
    }
    let resolved = |s: &Settings| {
        s.resolved_site_rules()
            .into_iter()
            .map(|rule| (rule.host, rule.rate, rule.reverb_on))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        resolved(&s),
        [
            ("youtube.com".to_owned(), Some(3.0), true),
            ("a.example".to_owned(), Some(0.3), false),
            ("b.example".to_owned(), None, true),
        ]
    );
    s.set_speed_wide_range(false);
    assert_eq!(resolved(&s)[1].1, Some(0.5));
    assert_eq!(resolved(&s)[0].1, Some(1.5));
    s.set_speed_wide_range(true);
    assert_eq!(resolved(&s)[1].1, Some(0.3), "the rule keeps its own");
    s.speed_modes_off = true;
    assert!(resolved(&s).is_empty());
    s.speed_modes_off = false;
    s.power = false;
    assert!(resolved(&s).is_empty());
}

#[test]
fn a_1_2_program_keeps_the_additions_but_not_the_wide_speeds() {
    // 1.2 knows the rate and clamps it to its own range, and none of the new keys.
    #[derive(Serialize, Deserialize)]
    struct OneTwo {
        speed_rate_speed: f64,
        #[serde(flatten)]
        extra: toml::Table,
    }
    let s = with_the_additions();
    let mut old: OneTwo = toml::from_str(&written(&s)).expect("1.2 reads it");
    old.speed_rate_speed = old.speed_rate_speed.min(1.5);
    let (back, _) = load_text(&toml::to_string_pretty(&old).expect("1.2 writes it"));
    assert_eq!(
        back,
        Settings {
            speed_rate_speed: 1.5,
            ..s
        }
    );
}
