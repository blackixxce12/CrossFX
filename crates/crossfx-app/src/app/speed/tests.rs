//! The speed modes in the controller (design §8.1, "app"; WP5). Every server here binds port 0,
//! never the real candidates: a CrossFX may be running on this machine.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crossfx_core::messages::{AudioToUi, DspParams};
use crossfx_core::{DeviceDirection, ModeReverb, Settings, SpeedMode, WindowsParity};
use crossfx_preset::{InputPresetStore, PresetStore};
use crossfx_ui::UiAction;
use serde_json::Value;

use super::*;
use crate::audio_link::FakeEngine;
use crate::browser::secrets::BrowserFile;
use crate::cli::{Cli, Command};
use crate::commands;

const OUT: DeviceDirection = DeviceDirection::Output;

/// An app started against a stand-in engine, with its output lane attached.
fn started_with(settings: Settings) -> (App, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("scratch directory");
    let engine = FakeEngine::new();
    let mut app = App::start_for_tests(
        settings,
        PresetStore::with_dirs(Vec::new(), dir.path().join("user")),
        InputPresetStore::with_dirs(Vec::new(), dir.path().join("Input")),
        &engine,
    );
    engine.feed(AudioToUi::Attached {
        direction: OUT,
        node_name: Some("alsa_output.speakers".to_owned()),
    });
    app.poll_audio();
    let _ = engine.take_sent();
    let _ = app.drain_events();
    (app, engine, dir)
}

fn started() -> (App, FakeEngine, tempfile::TempDir) {
    started_with(Settings::default())
}

/// [`started`] with the browser server on port 0, and its key.
fn serving() -> (App, FakeEngine, tempfile::TempDir, String) {
    serving_with(Settings::default())
}

fn serving_with(settings: Settings) -> (App, FakeEngine, tempfile::TempDir, String) {
    let (mut app, engine, dir) = started_with(settings);
    let file = BrowserFile::new().expect("random source");
    let key = file.secrets().key().to_owned();
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(400));
    let _ = app.drain_events();
    (app, engine, dir, key)
}

/// One request; the status and the body. The server closes every connection.
fn get(addr: SocketAddr, target: &str, key: &str) -> (u16, Vec<u8>) {
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("the server listens");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(
            format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\nX-CrossFX-Key: {key}\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    let head = String::from_utf8_lossy(&answer[..split]).into_owned();
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, answer[split + 4..].to_vec())
}

/// The state as a frame that has applied version 0 sees it: always a `200`.
fn state(addr: SocketAddr, key: &str) -> Value {
    let (status, body) = get(addr, "/v1/state?c=probe&v=0", key);
    assert_eq!(status, 200);
    serde_json::from_slice(&body).expect("JSON")
}

/// One frame's poll: `p` audible elements at our rate, none reverbed or pending in the page.
fn poll(addr: SocketAddr, key: &str, frame: &str, version: u64, playing: u16) -> u16 {
    get(
        addr,
        &format!(
            "/v1/state?c={frame}&v={version}&m={playing}&p={playing}&r=0&q=0&x=0&t=1\
             &h=tampermonkey&e=chromium&j=0&w=page&o=0&s=1&d=0&k=1"
        ),
        key,
    )
    .0
}

/// Each of `keys` appears in `raw`, in this order.
fn in_order(raw: &str, keys: &[&str]) {
    let mut from = 0;
    for key in keys {
        let at = raw[from..]
            .find(&format!("\"{key}\":"))
            .unwrap_or_else(|| panic!("{key} after byte {from} in {raw}"));
        from += at + key.len();
    }
}

fn speed_events(app: &mut App) -> Vec<AppEvent> {
    app.drain_events()
        .into_iter()
        .filter(|event| matches!(event, AppEvent::SpeedMode { .. }))
        .collect()
}

fn hall(engine: &FakeEngine) -> ModeReverb {
    engine.params().expect("params sent").mode_reverb
}

// ------------------------------------------------------------------------ mode and storage

#[test]
fn the_mode_is_stored_only_while_remembering_and_served_with_a_new_mode_since() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    let addr = app.browser_address().expect("listening");
    let (version, since) = app.browser_versions().unwrap();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let (after, after_since) = app.browser_versions().unwrap();
    assert_eq!(after, version + 1);
    assert_eq!(after_since, after, "a new mode starts at its own version");
    assert!(after_since > since);
    let body = state(addr, &key);
    assert_eq!(body["mode"], "slowed");
    assert_eq!(body["rate"], 0.85);
    assert_eq!(body["mode_since"], after_since);

    // Remembering off (the default): the mode is in memory, never in the saved copy.
    assert_eq!(app.speed_mode(), SpeedMode::Slowed);
    let mut saved = app.settings().clone();
    saved.sanitise();
    assert_eq!(saved.speed_mode, SpeedMode::Original);
    // On: stored.
    app.set_speed_mode_remember(true);
    let mut saved = app.settings().clone();
    saved.sanitise();
    assert_eq!(saved.speed_mode, SpeedMode::Slowed);
    // Normal chosen: removed. Remembering off again: removed, and the current mode kept.
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    app.set_speed_mode_remember(false);
    assert_eq!(
        app.speed_mode(),
        SpeedMode::Speed,
        "the switch never changes the mode"
    );
    let mut saved = app.settings().clone();
    saved.sanitise();
    assert_eq!(saved.speed_mode, SpeedMode::Original);
    app.stop_the_browser_server();
}

#[test]
fn a_stored_mode_comes_back_at_start_only_while_remembering() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    for (remember, expected) in [
        (false, SpeedMode::Original),
        (true, SpeedMode::SlowedReverb),
    ] {
        std::fs::write(
            &path,
            format!("speed_mode = \"slowed_reverb\"\nspeed_mode_remember = {remember}\n"),
        )
        .unwrap();
        let (app, _engine, _scratch) = started_with(Settings::load_from(&path));
        assert_eq!(app.speed_mode(), expected, "remember = {remember}");
    }
}

#[test]
fn a_rate_or_strength_change_bumps_the_version_but_not_mode_since() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let addr = app.browser_address().unwrap();
    let (version, since) = app.browser_versions().unwrap();
    // The first change lands at once; within 250 ms the next is held for the coalescing.
    std::thread::sleep(Duration::from_millis(300));
    app.set_speed_rate(SpeedMode::SlowedReverb, 0.80);
    assert_eq!(app.browser_versions().unwrap(), (version + 1, since));
    app.set_reverb_strength(70);
    app.set_speed_rate(SpeedMode::SlowedReverb, 0.75);
    assert_eq!(
        app.browser_versions().unwrap(),
        (version + 1, since),
        "a drag is coalesced to four a second"
    );
    // The last value lands within 250 ms, by the server's own housekeeping.
    std::thread::sleep(Duration::from_millis(600));
    let body = state(addr, &key);
    assert_eq!(body["rate"], 0.75);
    assert_eq!(body["reverb"]["strength"], 70);
    assert_eq!(body["mode_since"], since);
    assert_eq!(body["version"], version + 2);
    // A rate of a mode that is not selected only updates the setting.
    let before = app.browser_versions().unwrap();
    app.set_speed_rate(SpeedMode::Speed, 1.35);
    assert_eq!(app.settings().speed_rate_speed, 1.35);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(app.browser_versions().unwrap(), before);
    app.stop_the_browser_server();
}

#[test]
fn power_off_the_opt_out_and_everything_make_the_effective_mode_normal() {
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    assert_eq!(app.effective_speed_mode(), SpeedMode::Speed);
    app.handle(&[UiAction::TogglePower]);
    assert_eq!(app.effective_speed_mode(), SpeedMode::Original, "power off");
    assert_eq!(app.speed_mode(), SpeedMode::Speed, "the choice is kept");
    app.handle(&[UiAction::TogglePower]);
    app.set_speed_modes_off(true);
    assert!(app.speed_modes_hidden());
    assert_eq!(app.effective_speed_mode(), SpeedMode::Original, "opt-out");
    assert_eq!(
        app.set_speed_mode(SpeedMode::Slowed),
        Err(SPEED_MODES_HIDDEN),
        "the command line and D-Bus are refused while hidden"
    );
    app.set_speed_modes_off(false);
    // Everything is not offered in this version, so its settings value is what hides them.
    app.settings.windows_parity = WindowsParity::Full;
    assert_eq!(
        app.speed_modes_hidden(),
        app.settings.windows_parity.speed_modes_hidden()
    );
}

#[test]
fn the_server_serves_normal_with_the_power_off() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app.browser_address().unwrap();
    app.handle(&[UiAction::TogglePower]);
    let body = state(addr, &key);
    assert_eq!(body["mode"], "original");
    assert!(body["rate"].is_null());
    assert!(
        app.browser_address().is_some(),
        "a chosen mode keeps the server listening"
    );
    app.stop_the_browser_server();
}

// -------------------------------------------------------------------------------- lifecycle

#[test]
fn the_server_listens_only_while_wanted() {
    let (mut app, _engine, _dir) = started();
    let file = BrowserFile::new().unwrap();
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    assert!(
        app.browser_address().is_none(),
        "Normal, no script seen, no link: no open port"
    );
    let status = app.browser_status();
    assert_eq!((status.listening, status.error), (None, None));
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app.browser_address().expect("a mode is chosen");
    assert_eq!(
        addr.ip(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    );
    app.set_speed_mode(SpeedMode::Original).unwrap();
    assert!(app.browser_address().is_none());
    // A link keeps it listening while it lives.
    let url = app.browser_link(crate::browser::NonceKind::Link).unwrap();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert!(app.browser_address().is_some());
    app.stop_the_browser_server();
    assert!(app.browser_address().is_none());
}

#[test]
fn a_script_seen_before_keeps_the_server_listening_in_normal() {
    let (mut app, _engine, _dir) = started();
    let mut file = BrowserFile::new().unwrap();
    file.script_seen = 1;
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    assert!(app.browser_address().is_some());
    assert_eq!(app.browser_status().script_seen, 1);
    app.stop_the_browser_server();
}

#[test]
fn the_opt_out_stops_the_server_after_serving_normal_and_back_on_listens_again() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app.browser_address().unwrap();
    assert_eq!(state(addr, &key)["rate"], 0.85);
    let during = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        state(addr, &key)
    });
    app.set_speed_modes_off(true);
    let during = during.join().unwrap();
    assert_eq!(during["mode"], "original");
    assert!(during["rate"].is_null(), "the scripts got rate: null first");
    assert!(app.browser_address().is_none());
    assert!(app.browser_status().listening.is_none());
    assert!(
        TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err(),
        "the port is closed"
    );
    app.set_speed_modes_off(false);
    assert!(app.browser_address().is_some(), "listening again");
    app.stop_the_browser_server();
}

#[test]
fn a_busy_port_is_said_in_the_status_and_tried_again_later() {
    let holder = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap().port();
    let (mut app, _engine, _dir) = started();
    app.serve_the_browser_for_tests(
        vec![held],
        BrowserFile::new().unwrap(),
        Duration::from_millis(100),
    );
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert!(app.browser_address().is_none());
    assert_eq!(app.browser_status().error.as_deref(), Some("ports_busy"));
    let retry = app.browser.retry_at.expect("a retry is due");
    assert!(app.speed_deadline().is_some_and(|due| due <= retry));
    assert!(retry > Instant::now() + RETRY_INTERVAL - Duration::from_secs(1));
    drop(holder);
    app.poll_audio_at(Instant::now() + RETRY_INTERVAL + Duration::from_secs(1));
    assert_eq!(app.browser_address().map(|a| a.port()), Some(held));
    assert_eq!(app.browser_status().error, None);
    app.stop_the_browser_server();
}

#[test]
fn a_later_port_raises_the_port_notice() {
    let holder = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap().port();
    let (mut app, _engine, _dir) = started();
    app.serve_the_browser_for_tests(
        vec![held, 0],
        BrowserFile::new().unwrap(),
        Duration::from_millis(100),
    );
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    assert!(app.browser_status().preferred_port_taken);
    let notice = app.browser_port_notice().expect("the notice");
    assert!(notice.contains(&held.to_string()), "{notice}");
    assert!(
        app.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Notice { message } if *message == notice)),
        "said in the window"
    );
    app.stop_the_browser_server();
}

// ------------------------------------------------------------------------------- the gate

#[test]
fn the_gate_engages_the_hall_on_the_speakers_and_power_off_takes_it_away() {
    let (mut app, engine, _dir, key) = serving();
    app.set_reverb_strength(70);
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let addr = app.browser_address().unwrap();
    let (_, since) = app.browser_versions().unwrap();
    assert_eq!(hall(&engine), ModeReverb::Off, "nothing audible yet");
    assert_eq!(app.reverb_state(), (ReverbState::Waiting, None));

    // A frame below mode_since does not count; one at it does.
    poll(addr, &key, "f0", since - 1, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    poll(addr, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Hall { strength: 70 });
    assert_eq!(app.reverb_state(), (ReverbState::On, None));
    assert_eq!(state(addr, &key)["reverb"]["crossfx_engaged"], true);
    // Never on what an application's own route plays: those build their own parameters.
    assert_eq!(app.params().mode_reverb, ModeReverb::Off);

    // Power off: no reverb at all (answer 9.4), and the browser at normal speed.
    app.handle(&[UiAction::TogglePower]);
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(
        app.reverb_state(),
        (ReverbState::Unavailable, Some(ReverbReason::PowerOff))
    );
    app.handle(&[UiAction::TogglePower]);

    // Another mode takes the gate down at once.
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(app.reverb_state(), (ReverbState::Off, None));
    app.stop_the_browser_server();
}

#[test]
fn the_original_fxsound_makes_the_reverb_unavailable_until_the_lane_processes() {
    let (mut app, engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let addr = app.browser_address().unwrap();
    engine.feed(AudioToUi::Warning {
        direction: Some(OUT),
        message: crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING),
    });
    engine.feed(AudioToUi::Attached {
        direction: OUT,
        node_name: None,
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::OriginalFxSound)
    );
    std::thread::sleep(Duration::from_millis(400));
    let version = state(addr, &key)["version"].as_u64().unwrap();
    let body = state(addr, &key);
    assert_eq!(body["reverb"]["crossfx_available"], false);
    // A playing frame does not engage the Hall while it cannot sound.
    let (_, since) = app.browser_versions().unwrap();
    poll(addr, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(
        app.reverb_state(),
        (
            ReverbState::Unavailable,
            Some(ReverbReason::OriginalFxSound)
        )
    );
    // While FxSound runs the lane stays on its device, playing nothing: attaching is no sign.
    engine.feed(AudioToUi::Attached {
        direction: OUT,
        node_name: Some("alsa_output.speakers".to_owned()),
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::OriginalFxSound),
        "attached, the lane still stands aside"
    );
    // FxSound quits: the lane processes, and the reverb is available again, with a new version.
    engine.feed(AudioToUi::Status {
        direction: OUT,
        status: crossfx_core::AudioStatus {
            processing: true,
            ..crossfx_core::AudioStatus::default()
        },
    });
    app.poll_audio();
    assert_eq!(app.crossfx_reverb_unavailable(), None);
    // A change other than the mode is served within 250 ms (the server's coalescing).
    std::thread::sleep(Duration::from_millis(400));
    let body = state(addr, &key);
    assert_eq!(body["reverb"]["crossfx_available"], true);
    assert!(body["version"].as_u64().unwrap() > version);
    app.stop_the_browser_server();
}

#[test]
fn no_engine_or_no_output_lane_is_no_output_lane() {
    let app = App::headless_for_tests();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::NoOutputLane)
    );
    let (mut app, engine, _dir) = started();
    assert_eq!(app.crossfx_reverb_unavailable(), None);
    engine.feed(AudioToUi::Attached {
        direction: OUT,
        node_name: None,
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::NoOutputLane)
    );
}

#[test]
fn browser_streams_all_on_routes_make_the_reverb_unavailable_on_linux() {
    use crossfx_core::AppKey;
    use crossfx_core::messages::AppStream;
    let (mut app, engine, _dir) = started();
    let stream = |id, binary: &str, route: Option<&str>| AppStream {
        id,
        direction: OUT,
        app: AppKey {
            binary: binary.to_owned(),
            ..AppKey::default()
        },
        route: route.map(str::to_owned),
    };
    let expected =
        |off: bool| (off && cfg!(target_os = "linux")).then_some(ReverbReason::BrowserNotOnLane);
    let mut cases = vec![
        (vec![], false),
        (vec![stream(1, "/usr/lib/firefox/firefox", None)], false),
        (
            vec![stream(1, "/usr/lib/firefox/firefox", Some("Music"))],
            true,
        ),
        (
            vec![
                stream(1, "firefox", Some("Music")),
                stream(2, "chromium", None),
            ],
            false,
        ),
        // Only a game on a route: no browser stream is known.
        (vec![stream(3, "bf6.exe", Some("Gaming"))], false),
    ];
    for (streams, off) in cases.drain(..) {
        engine.feed(AudioToUi::AppStreams(streams.clone()));
        app.poll_audio();
        assert_eq!(
            app.crossfx_reverb_unavailable(),
            expected(off),
            "{streams:?}"
        );
    }
    assert!(is_browser_binary(
        "C:\\Program Files\\BraveSoftware\\brave.exe"
    ));
    assert!(is_browser_binary("MSEDGE.EXE"));
    assert!(!is_browser_binary("spotify"));
}

#[test]
fn the_route_params_stay_dry_while_the_lane_runs_the_hall() {
    let (mut app, engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let (_, since) = app.browser_versions().unwrap();
    poll(app.browser_address().unwrap(), &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::DEFAULT_HALL);
    assert_eq!(app.played_params().mode_reverb, ModeReverb::DEFAULT_HALL);
    // The snapshot the routes compare with carries no Hall.
    assert_eq!(app.params().mode_reverb, ModeReverb::Off);
    let lane = DspParams {
        mode_reverb: ModeReverb::Off,
        ..app.played_params()
    };
    assert_eq!(lane, *app.params());
    app.stop_the_browser_server();
}

// ------------------------------------------------------------------------- status and stream

#[test]
fn the_status_carries_the_speed_mode_block_in_its_documented_order() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let json = commands::status_json(&app);
    assert!(!json.contains(&key), "never the key");
    let doc: Value = serde_json::from_str(&json).unwrap();
    let block = doc["speed_mode"].as_object().expect("the block");
    // The order as serialised (serde_json's `Value` sorts its keys).
    let raw = &json[json.find(r#""speed_mode":"#).expect("the key")..];
    in_order(
        raw,
        &[
            "mode",
            "effective",
            "hidden",
            "remember",
            "rate",
            "rates",
            "reverb_strength",
            "reverb",
            "reverb_reason",
            "reverb_tune",
            "browser",
        ],
    );
    assert_eq!(block["mode"], "slowed_reverb");
    assert_eq!(block["effective"], "slowed_reverb");
    assert_eq!(block["rate"], 0.85);
    assert_eq!(block["rates"]["speed"], 1.25);
    assert_eq!(block["reverb_strength"], 50);
    assert_eq!(block["reverb"], "waiting");
    assert!(block["reverb_reason"].is_null());
    let browser = block["browser"].as_object().unwrap();
    in_order(
        &raw[raw.find(r#""browser":"#).unwrap()..],
        &[
            "listening",
            "error",
            "preferred_port_taken",
            "key",
            "frames",
            "playing",
            "reverb_in_page",
            "pending_in_page",
        ],
    );
    assert_eq!(browser["key"], true);
    assert!(
        browser["listening"]
            .as_str()
            .is_some_and(|at| at.starts_with("127.0.0.1:"))
    );
    // The schema's existing keys keep their places: the new block is the last.
    assert!(json.find(r#""apps_hidden":"#).unwrap() < json.find(r#""speed_mode":"#).unwrap());

    let text = commands::run(&mut app, &[Command::Status { json: false }]).stdout;
    let line = text
        .lines()
        .find(|line| line.starts_with("speed_mode:"))
        .expect("the line");
    assert!(
        line.starts_with("speed_mode: slowed_reverb (0.85x, reverb waiting, strength 50%), browser: 0 of 0 frames playing, script 1"),
        "{line}"
    );
    app.stop_the_browser_server();
}

#[test]
fn normal_with_no_script_seen_prints_no_speed_mode_line() {
    let (mut app, _engine, _dir) = started();
    let text = commands::run(&mut app, &[Command::Status { json: false }]).stdout;
    assert!(!text.contains("speed_mode"), "{text}");
    let doc: Value = serde_json::from_str(&commands::status_json(&app)).unwrap();
    assert_eq!(doc["speed_mode"]["mode"], "original");
    assert!(doc["speed_mode"]["rate"].is_null());
    assert_eq!(doc["speed_mode"]["reverb"], "off");
    assert!(doc["speed_mode"]["browser"]["listening"].is_null());
}

#[test]
fn a_drag_says_the_speed_mode_at_most_once_a_second_and_its_last_value() {
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert_eq!(speed_events(&mut app).len(), 1, "a new mode at once");
    app.set_speed_rate(SpeedMode::Slowed, 0.80);
    app.set_speed_rate(SpeedMode::Slowed, 0.75);
    assert!(speed_events(&mut app).is_empty(), "held within the second");
    let due = app.next_deadline().expect("the held event is due");
    assert!(due <= Instant::now() + WATCH_INTERVAL);
    app.poll_audio_at(Instant::now() + WATCH_INTERVAL + Duration::from_millis(50));
    let events = speed_events(&mut app);
    assert_eq!(events.len(), 1);
    let AppEvent::SpeedMode { rate, .. } = &events[0] else {
        unreachable!()
    };
    assert_eq!(*rate, Some(0.75), "the last value");
    assert!(speed_events(&mut app).is_empty());
}

#[test]
fn each_switch_says_one_speed_mode_event_with_hidden_and_remember() {
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode_remember(true);
    let events = speed_events(&mut app);
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        AppEvent::SpeedMode {
            remember: true,
            hidden: false,
            ..
        }
    ));
    app.set_speed_modes_off(true);
    let events = speed_events(&mut app);
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        AppEvent::SpeedMode {
            remember: true,
            hidden: true,
            ..
        }
    ));
    assert_eq!(
        events[0].to_plain(),
        "speed_mode mode=original effective=original rate= strength=50 hidden=true remember=true"
    );
    // Nothing changed: nothing said.
    app.set_speed_modes_off(true);
    assert!(speed_events(&mut app).is_empty());
}

#[test]
fn the_browser_event_says_the_server_listening_and_going() {
    let (mut app, _engine, _dir) = started();
    app.serve_the_browser_for_tests(
        vec![0],
        BrowserFile::new().unwrap(),
        Duration::from_millis(100),
    );
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let browser: Vec<AppEvent> = app
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event, AppEvent::Browser { .. }))
        .collect();
    assert_eq!(browser.len(), 1);
    let AppEvent::Browser { listening, .. } = &browser[0] else {
        unreachable!()
    };
    assert!(listening.is_some());
    app.stop_the_browser_server();
}

// ------------------------------------------------------------------------------ command line

#[test]
fn speed_mode_takes_every_key_and_alias_and_the_url_is_a_question() {
    use clap::Parser as _;
    for (value, mode) in [
        ("original", SpeedMode::Original),
        ("Normal", SpeedMode::Original),
        ("slowed", SpeedMode::Slowed),
        ("SPEED", SpeedMode::Speed),
        ("slowed_reverb", SpeedMode::SlowedReverb),
        ("slowed-reverb", SpeedMode::SlowedReverb),
        ("slowed+reverb", SpeedMode::SlowedReverb),
    ] {
        let cli = Cli::try_parse_from(["crossfx", &format!("--speed-mode={value}")]).unwrap();
        assert_eq!(cli.commands(), [Command::SpeedMode(mode)], "{value}");
        assert!(Command::SpeedMode(mode).honoured_at_cold_start());
        assert_eq!(
            Command::SpeedMode(mode).parity_class(),
            crossfx_core::ParityClass::Full
        );
    }
    let cli = Cli::try_parse_from(["crossfx", "--speed_mode", "speed"]).unwrap();
    assert_eq!(cli.commands(), [Command::SpeedMode(SpeedMode::Speed)]);
    assert!(Cli::try_parse_from(["crossfx", "--speed-mode=fast"]).is_err());

    let cli = Cli::try_parse_from(["crossfx", "--browser-install-url", "--power=0"]).unwrap();
    assert!(cli.is_query());
    assert_eq!(cli.commands(), [Command::BrowserInstallUrl]);
    assert!(!Command::BrowserInstallUrl.honoured_at_cold_start());
    // No CrossFX running: refused like `--status`.
    let dir = tempfile::tempdir().unwrap();
    let answer = commands::answer_without_an_instance(
        &[Command::BrowserInstallUrl],
        &dir.path().join("apps.toml"),
        &dir.path().join("settings.toml"),
    )
    .expect("answered");
    assert!(answer.failed);
}

#[test]
fn the_command_line_sets_the_mode_and_prints_a_link_kind_url() {
    let (mut app, _engine, _dir, _key) = serving();
    let outcome = commands::run(&mut app, &[Command::SpeedMode(SpeedMode::Speed)]);
    assert!(!outcome.failed, "{}", outcome.stderr);
    assert_eq!(app.speed_mode(), SpeedMode::Speed);
    let outcome = commands::run(&mut app, &[Command::BrowserInstallUrl]);
    assert!(!outcome.failed, "{}", outcome.stderr);
    assert!(
        outcome.stdout.starts_with("http://127.0.0.1:"),
        "{}",
        outcome.stdout
    );
    assert!(outcome.stdout.contains("/install/"), "{}", outcome.stdout);
    assert!(outcome.window.is_empty());
    app.set_speed_modes_off(true);
    let outcome = commands::run(&mut app, &[Command::SpeedMode(SpeedMode::Slowed)]);
    assert!(outcome.failed);
    assert_eq!(outcome.stderr, SPEED_MODES_HIDDEN);
    let outcome = commands::run(&mut app, &[Command::BrowserInstallUrl]);
    assert!(outcome.failed);
    app.stop_the_browser_server();
}

#[test]
fn the_self_test_reports_the_instance_s_server() {
    use crate::selftest::BrowserProbe;
    let (_tmp, mut env) = crate::selftest::tests::installed();
    env.browser = BrowserProbe::Instance(Some("127.0.0.1:27463".to_owned()));
    let report = crate::selftest::run(&env).render(false);
    assert!(
        report.lines().any(
            |line| line == "browser_server: ok (listening on 127.0.0.1:27463)"
                || line.starts_with("browser_server: ok")
        ),
        "{report}"
    );
    // A test port this test holds stands in for the four: never the real ones.
    let holder = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap().port();
    env.browser = BrowserProbe::Ports(vec![held]);
    let report = crate::selftest::run(&env);
    assert!(!report.ok(), "every port held");
    let rendered = report.render(false);
    let line = rendered
        .lines()
        .find(|line| line.starts_with("browser_server:"))
        .unwrap_or_else(|| panic!("{rendered}"));
    assert_eq!(
        line,
        format!(
            "browser_server: fail ports {held} all in use: a running CrossFX holds one, and if \
             none runs the browser script cannot reach CrossFX"
        ),
        "one line, no stray break"
    );
    env.browser = BrowserProbe::Skip;
    assert!(
        crate::selftest::run(&env)
            .render(false)
            .contains("browser_server: skip")
    );
}
