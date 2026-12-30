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

/// [`state`], asked again every 25 ms until `done` holds, for at most 3 s (review finding pb1): a
/// held change is applied in a housekeeping round, one at most every 250 ms and at least 250 ms
/// after the last bump, so a fixed sleep races the workers' phase on a loaded machine.
fn state_until(addr: SocketAddr, key: &str, done: impl Fn(&Value) -> bool) -> Value {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let body = state(addr, key);
        if done(&body) || Instant::now() >= until {
            return body;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// One frame's poll on the answer of the running instance (`app`'s): `p` audible elements at our
/// rate, none reverbed or pending in the page.
fn poll(app: &App, key: &str, frame: &str, version: u64, playing: u16) -> u16 {
    let addr = app.browser_address().expect("the server listens");
    let instance = app.browser_instance().expect("the server listens");
    get(
        addr,
        &format!(
            "/v1/state?c={frame}&v={version}&i={instance}&m={playing}&p={playing}&r=0&q=0&x=0&t=1\
             &h=tampermonkey&e=chromium&j=0&w=page&o=0&s={rev}&d=0&k=1",
            rev = crate::browser::script::SCRIPT_REV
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
    // The last value lands by the server's own housekeeping, within about half a second.
    let body = state_until(addr, &key, |body| {
        body["rate"] == 0.75 && body["reverb"]["strength"] == 70
    });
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
    // Everything is not offered in 1.1: a later version's `full` in settings.toml runs as
    // Interface and sound here, and hides and stops nothing (review finding pb10). The core's
    // ParityClass tests cover the level once it is offered.
    app.settings.windows_parity = WindowsParity::Full;
    assert!(!app.speed_modes_hidden());
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert_eq!(app.effective_speed_mode(), SpeedMode::Slowed);
}

/// The same with a server: `full` stored keeps it listening and serving the selected mode.
#[test]
fn a_stored_everything_keeps_the_server_serving_in_this_version() {
    let (mut app, _engine, _dir, key) = serving();
    app.settings.windows_parity = WindowsParity::Full;
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app
        .browser_address()
        .expect("listening at a stored Everything");
    assert_eq!(state(addr, &key)["mode"], "slowed");
    app.stop_the_browser_server();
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
    poll(&app, &key, "f0", since - 1, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    poll(&app, &key, "f1", since, 1);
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
fn a_custom_reverb_config_engages_its_type_and_is_served_to_the_browser() {
    let (mut app, engine, _dir, key) = serving();
    let config = crossfx_core::ReverbConfig {
        rt60_s: 3.25,
        pre_delay_ms: 42.0,
        damping_hz: 5_500.0,
        hp_hz: 160.0,
        lp_hz: 9_000.0,
        stereo_width: 1.4,
        ..crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Cathedral)
    };
    app.set_reverb_config(config);
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let addr = app.browser_address().unwrap();
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), config.to_mode_reverb(50));
    let body = state_until(addr, &key, |body| {
        body["reverb"]["algorithm"] == "cathedral"
    });
    assert_eq!(body["reverb"]["rt60_s"], 3.25);
    assert_eq!(body["reverb"]["pre_ms"], 42.0);
    assert_eq!(body["reverb"]["damp_hz"], 5500.0);
    assert_eq!(body["reverb"]["hp_hz"], 160.0);
    assert_eq!(body["reverb"]["lp_hz"], 9000.0);
    let close = |actual: &Value, wanted: f64| {
        let got = actual.as_f64().expect("number");
        assert!((got - wanted).abs() < 1e-5, "{got} vs {wanted}");
    };
    close(&body["reverb"]["stereo_width"], 1.4);
    assert_eq!(body["reverb"]["strength"], 50);
    // Selecting another type moves both the engine's snapshot and the served parameters.
    let room = crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Room);
    app.set_reverb_config(room);
    app.poll_audio();
    assert_eq!(hall(&engine), room.to_mode_reverb(50));
    let body = state_until(addr, &key, |body| body["reverb"]["algorithm"] == "room");
    assert_eq!(body["reverb"]["lp_hz"], 14000.0);
    close(&body["reverb"]["stereo_width"], 0.9);
    // Power off: no reverb and the browser at normal speed / no reverb parameters.
    app.handle(&[UiAction::TogglePower]);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    let body = state_until(addr, &key, |body| body["mode"] == "original");
    assert_eq!(body["rate"], Value::Null);
    assert!(body.get("reverb").is_none());
    app.stop_the_browser_server();
}

#[test]
fn a_paused_track_takes_the_hall_away_at_once_and_ends_its_tail() {
    let (mut app, engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
    app.poll_audio();
    assert_ne!(hall(&engine), ModeReverb::Off);
    let tails = |engine: &FakeEngine| -> Vec<_> {
        engine
            .take_events()
            .into_iter()
            .filter(|(_, event)| matches!(event, DspEvent::ReverbTail(_)))
            .collect()
    };
    assert_eq!(tails(&engine), []);
    poll(&app, &key, "f1", since + 1, 0);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(
        tails(&engine),
        [(OUT, DspEvent::ReverbTail(crossfx_core::TailEnd::Stopped))]
    );
    // Another mode is no end of the sound: the tail rings out under the music as before.
    poll(&app, &key, "f1", since + 2, 1);
    app.poll_audio();
    assert_ne!(hall(&engine), ModeReverb::Off);
    let _ = tails(&engine);
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(tails(&engine), []);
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
    let version = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == false
    })["version"]
        .as_u64()
        .unwrap();
    let body = state(addr, &key);
    assert_eq!(body["reverb"]["crossfx_available"], false);
    // A playing frame does not engage the Hall while it cannot sound.
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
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
    // Served at once: `crossfx_available` is no slider drag the server coalesces (pb4).
    let body = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == true
    });
    assert_eq!(body["reverb"]["crossfx_available"], true);
    assert!(body["version"].as_u64().unwrap() > version);
    app.stop_the_browser_server();
}

/// A resolution whose effective entry is the APO (the rest from the resolver's default facts).
fn apo_resolution() -> crossfx_core::audio_mode::Resolution {
    let mut resolution = crossfx_core::audio_mode::resolve(
        &crossfx_core::AudioMode::Cable,
        &crossfx_core::audio_mode::ModeFacts::default(),
    );
    resolution.chosen = crossfx_core::AudioMode::Apo;
    resolution.effective = Some(crossfx_core::audio_mode::Entry::Apo);
    resolution.unavailable = None;
    resolution
}

fn apo_heartbeat(
    minor: u16,
    state: crossfx_core::apo::ApoAckState,
) -> crossfx_core::apo::ApoHeartbeat {
    crossfx_core::apo::ApoHeartbeat {
        pid: 1234,
        lock_serial: 1,
        mode: 0,
        applied_generation: 1,
        applied_major: 1,
        applied_minor: minor,
        known_minor: minor,
        channel_mask: 3,
        state,
        sample_rate: 48_000,
        channels: 2,
        frames_total: 480,
        processed_frames: 480,
        written_at: 1,
        budget_left_frames: 100,
    }
}

fn apo_snapshot(
    heartbeat: crossfx_core::apo::ApoHeartbeat,
    fresh: bool,
    processing: bool,
) -> AudioToUi {
    AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: Some(heartbeat),
        fresh,
        processing,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 0,
    })
}

/// The control blob the output lane would write for the engine's latest parameters: engaged,
/// generation 1, a live lease, encoded by the same writer the audio thread uses.
fn encoded_output_blob(engine: &FakeEngine) -> Vec<u8> {
    let params = engine.params().expect("params sent");
    let blob = crossfx_core::apo::ApoControlBlob {
        engaged: true,
        generation: 1,
        renewed_at: 134_000_000_000_000_000,
        lease_ms: crossfx_core::apo::APO_LEASE_MS,
        params,
        budget_frames: 0,
        ..crossfx_core::apo::ApoControlBlob::default()
    };
    crossfx_core::apo::encode_apo_blob(&blob)
}

#[test]
fn apo_mode_sends_custom_v1_1_and_needs_a_fresh_output_heartbeat_only_for_availability() {
    use crossfx_core::apo::ApoAckState;

    let (mut app, engine, _dir, key) = serving();
    app.audio_mode = Some(apo_resolution());
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let (_, since) = app.browser_versions().unwrap();

    // Old v1.0 APO mode with its default Hall: the blob is the frozen v1.0 (minor 0) layout,
    // and the heartbeats report applied_minor 0. Hall is available without minor 1.
    engine.feed(apo_snapshot(
        apo_heartbeat(0, ApoAckState::Processing),
        true,
        true,
    ));
    poll(&app, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(app.crossfx_reverb_unavailable(), None);
    assert_eq!(app.reverb_state(), (ReverbState::On, None));
    assert_eq!(hall(&engine), ModeReverb::Hall { strength: 50 });
    let blob = encoded_output_blob(&engine);
    assert_eq!(blob.len(), 372, "Hall is v1.0");
    assert_eq!(u16::from_le_bytes([blob[6], blob[7]]), 0);
    let addr = app.browser_address().unwrap();
    let body = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == true
    });
    assert_eq!(body["reverb"]["crossfx_available"], true);

    // Choose a Custom type while the v1.0 APO still reports minor 0. The selected Custom blob
    // must already go to the lane on the wire (v1.1, minor 1) so a new DLL can decode it and
    // report applied_minor 1; the heartbeat gate only says the reverb is not available yet.
    let custom = crossfx_core::ReverbConfig {
        rt60_s: 2.2,
        ..crossfx_core::ReverbConfig::default()
    };
    app.set_reverb_config(custom);
    assert_eq!(
        hall(&engine),
        custom.to_mode_reverb(50),
        "Custom must be sent before the heartbeat proves minor 1"
    );
    let blob = encoded_output_blob(&engine);
    assert_eq!(blob.len(), 404, "Custom is v1.1");
    assert_eq!(u16::from_le_bytes([blob[6], blob[7]]), 1);
    let decoded = crossfx_core::apo::decode_apo_blob(&blob).expect("v1.1 decodes");
    assert_eq!(decoded.params.mode_reverb, custom.to_mode_reverb(50));
    // The old v1.0 reader takes the same bytes with header minor 0 as Off (compatibility).
    let mut old_view = blob.clone();
    old_view[6..8].copy_from_slice(&0_u16.to_le_bytes());
    assert_eq!(
        crossfx_core::apo::decode_apo_blob(&old_view)
            .expect("known prefix")
            .params
            .mode_reverb,
        ModeReverb::Off
    );
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::ApoCannotApplyReverb),
        "minor 0 heartbeat has not proved v1.1 Custom"
    );
    assert_eq!(
        app.reverb_state(),
        (
            ReverbState::Unavailable,
            Some(ReverbReason::ApoCannotApplyReverb)
        )
    );
    let body = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == false
    });
    assert_eq!(
        body["reverb"]["crossfx_available"], false,
        "page reverbs in-page"
    );
    assert_eq!(hall(&engine), custom.to_mode_reverb(50), "still sent");

    // A new APO decodes the v1.1 blob and reports a fresh Processing heartbeat with
    // applied_minor 1: the gate opens and both status and browser say available.
    engine.feed(apo_snapshot(
        apo_heartbeat(1, ApoAckState::Processing),
        true,
        true,
    ));
    app.poll_audio();
    assert_eq!(app.crossfx_reverb_unavailable(), None);
    assert_eq!(app.reverb_state(), (ReverbState::On, None));
    assert_eq!(app.mode_reverb(), custom.to_mode_reverb(50));
    let body = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == true
    });
    assert_eq!(body["reverb"]["crossfx_available"], true);

    // Stale, PassThrough and an old minor 0 heartbeat all make it unavailable (in-page
    // fallback) again, while the Custom snapshot stays on the lane for a new DLL to read.
    for (what, snapshot) in [
        (
            "stale",
            apo_snapshot(apo_heartbeat(1, ApoAckState::Processing), false, false),
        ),
        (
            "pass through",
            apo_snapshot(apo_heartbeat(1, ApoAckState::PassThrough), true, false),
        ),
        (
            "old minor 0",
            apo_snapshot(apo_heartbeat(0, ApoAckState::Processing), true, true),
        ),
    ] {
        engine.feed(snapshot);
        app.poll_audio();
        assert_eq!(
            app.crossfx_reverb_unavailable(),
            Some(ReverbReason::ApoCannotApplyReverb),
            "{what}"
        );
        assert_eq!(
            app.reverb_state(),
            (
                ReverbState::Unavailable,
                Some(ReverbReason::ApoCannotApplyReverb)
            ),
            "{what}"
        );
        assert_eq!(
            hall(&engine),
            custom.to_mode_reverb(50),
            "{what}: Custom stays on the wire"
        );
        let body = state_until(addr, &key, |body| {
            body["reverb"]["crossfx_available"] == false
        });
        assert_eq!(body["reverb"]["crossfx_available"], false, "{what}");
    }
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
}

#[test]
fn the_route_params_stay_dry_while_the_lane_runs_the_hall() {
    let (mut app, engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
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
            "reverb_in_normal",
            "reverb_in_speed",
            "keep_pitch",
            "wide_range",
            "site_rules",
            "site_rules_ignored",
            "page_tools",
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
        line.starts_with(&format!(
            "speed_mode: slowed_reverb (0.85x, reverb waiting, strength 50%), browser: 0 of 0 frames playing, script {}",
            crate::browser::script::SCRIPT_REV
        )),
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
fn the_status_names_the_additions_and_counts_the_rules_without_their_sites() {
    let settings: Settings = toml::from_str(
        r#"
        speed_keep_pitch = true
        speed_wide_range = true
        speed_reverb_in_normal = true
        [[speed_site_rules]]
        site = "secret-site.example"
        mode = "speed"
        [[speed_site_rules]]
        site = "www.secret-site.example"
        mode = "original"
        [[speed_site_rules]]
        site = "later-site.example"
        mode = "backwards"
        [page_tools]
        badge = true
        hold_rate = 3.0
        slower = "Shift+KeyZ"
        faster = "Ctrl+KeyX"
        "#,
    )
    .unwrap();
    let (mut app, _engine, _dir) = started_with(settings);
    let json = commands::status_json(&app);
    let doc: Value = serde_json::from_str(&json).unwrap();
    let block = &doc["speed_mode"];
    for key in ["keep_pitch", "wide_range", "reverb_in_normal"] {
        assert_eq!(block[key], true, "{key}");
    }
    assert_eq!(block["reverb_in_speed"], false);
    assert_eq!(block["site_rules"], 1);
    assert_eq!(block["site_rules_ignored"], 2);
    assert_eq!(
        block["page_tools"],
        serde_json::json!({
            "badge": true,
            "hold_rate": 3.0,
            "keys": { "slower": "Shift+KeyZ" },
        })
    );
    let text = commands::run(&mut app, &[Command::Status { json: false }]).stdout;
    let line = text
        .lines()
        .find(|line| line.starts_with("speed_mode:"))
        .expect("the line, with no script seen and in Normal");
    assert!(line.starts_with("speed_mode: original (reverb "), "{line}");
    assert!(
        line.contains(
            "strength 50%, reverb in normal, pitch kept, wide range, page badge, page keys 1, \
             site rules 1, site rules ignored 2), browser: "
        ),
        "{line}"
    );
    for said in [&json, &text] {
        assert!(!said.contains("-site.example"), "{said}");
    }
}

#[test]
fn normal_needs_the_script_only_for_the_reverb_or_a_rule() {
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    let (mut app, _engine, _dir) = started();
    let mut pane = app.settings_state();
    assert!(!app.speed_needs_the_script());
    app.handle_settings(&A::SetPageBadge(true), &mut pane);
    assert!(!app.speed_needs_the_script());
    let reverb = |on| A::SetModeReverb {
        mode: SpeedMode::Original,
        on,
    };
    app.handle_settings(&reverb(true), &mut pane);
    assert!(app.speed_needs_the_script());
    app.handle_settings(&reverb(false), &mut pane);
    assert!(!app.speed_needs_the_script());
    app.handle_settings(
        &A::AddSiteRule {
            site: "a.example".to_owned(),
            mode: SpeedMode::Slowed,
            hundredths: None,
        },
        &mut pane,
    );
    assert!(app.speed_needs_the_script() && app.script_facts().needs_script);
    app.handle(&[UiAction::TogglePower]);
    assert!(!app.speed_needs_the_script(), "no rule applies");
    app.handle(&[UiAction::TogglePower]);
    app.set_speed_modes_off(true);
    assert!(!app.speed_needs_the_script());
    app.stop_the_browser_server();
}

/// The whole way of a rule, from the settings to two frames of different sites, and back out of
/// everything CrossFX says.
#[test]
fn a_rule_reaches_its_sites_frames_only_and_no_event_or_status_names_it() {
    let mut settings = Settings::default();
    let site = crossfx_core::site_rules::normalise_site("secret-site.example").unwrap();
    let rule = crossfx_core::SiteRule::new(&site, SpeedMode::Speed, Some(1.4));
    settings.speed_site_rules.add(rule).unwrap();
    let (mut app, _engine, _dir) = started_with(settings);
    let file = BrowserFile::new().unwrap();
    let (key, proof) = (
        file.secrets().key().to_owned(),
        file.secrets().proof().to_owned(),
    );
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app.browser_address().unwrap();
    let ask = |host: &str| -> Value {
        let prints = crate::browser::site_print::query(&proof, host);
        let (status, body) = get(
            addr,
            &format!("/v1/state?c={}&s=8{prints}", host.len()),
            &key,
        );
        assert_eq!(status, 200);
        serde_json::from_slice(&body).unwrap()
    };
    let ruled = ask("www.secret-site.example");
    assert_eq!(
        (&ruled["mode"], &ruled["rate"]),
        (&"speed".into(), &1.4.into())
    );
    let other = ask("other-site.example");
    assert_eq!(other["mode"], "slowed");
    assert_eq!(other["rules"], true);
    app.poll_browser(Instant::now() + Duration::from_secs(5));
    let mut said = vec![
        ruled.to_string(),
        other.to_string(),
        commands::status_json(&app),
        commands::run(&mut app, &[Command::Status { json: false }]).stdout,
        format!("{:?}", app.browser_status()),
        format!("{:?}", app.browser_snapshot()),
    ];
    said.extend(app.drain_events().iter().map(|event| event.to_json(0)));
    for text in &said {
        assert!(!text.contains("-site.example"), "{text}");
    }
    // The power off: the fingerprint is still sent, and there is no rule.
    app.handle(&[UiAction::TogglePower]);
    let off = ask("www.secret-site.example");
    assert_eq!(off["mode"], "original");
    assert!(off.get("rules").is_none() && off.get("rule").is_none());
    app.stop_the_browser_server();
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

/// A frame whose player the script gave back to the page (F10): `playing` alone reads like a pause.
#[test]
fn the_browser_event_says_the_players_the_script_leaves_alone() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    let addr = app.browser_address().expect("the server listens");
    let instance = app.browser_instance().expect("the server listens");
    let mut now = Instant::now();
    let mut said = |app: &mut App, counts: &str| -> Option<String> {
        let query = format!("/v1/state?c=frame&v=1&i={instance}&m=1&t=1{counts}");
        get(addr, &query, &key);
        now += Duration::from_secs(5);
        app.poll_browser(now);
        app.drain_events()
            .into_iter()
            .rfind(|event| matches!(event, AppEvent::Browser { .. }))
            .map(|event| event.to_json(0))
    };
    let field = |json: &str, name: &str| serde_json::from_str::<Value>(json).unwrap()[name].clone();
    let taken = said(&mut app, "&p=1&x=0").expect("a new player");
    assert_eq!(field(&taken, "playing"), 1);
    assert_eq!(field(&taken, "uncontrolled"), 0);
    let given_back = said(&mut app, "&p=0&x=1").expect("it is the page's now");
    assert_eq!(field(&given_back, "playing"), 0);
    assert_eq!(field(&given_back, "uncontrolled"), 1);
    in_order(&given_back, &["playing", "script_silent", "uncontrolled"]);
    let paused = said(&mut app, "&p=0&x=0").expect("and paused: that alone is news too");
    assert_eq!(field(&paused, "playing"), 0);
    assert_eq!(field(&paused, "uncontrolled"), 0);
    assert_eq!(said(&mut app, "&p=0&x=0"), None, "nothing changed");
    // A speed written again, and how that ended (`f`).
    let told = said(&mut app, "&f=3.1.0").expect("told once");
    for (name, count) in [("rate_retries", 3), ("rate_cured", 1), ("rate_failed", 0)] {
        assert_eq!(field(&told, name), count, "{name}");
    }
    in_order(
        &told,
        &["uncontrolled", "rate_retries", "rate_cured", "rate_failed"],
    );
    assert_eq!(said(&mut app, "&f=3.1.0"), None);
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

/// A command line, run as the running instance runs one forwarded to it.
fn line(app: &mut App, args: &[&str]) -> commands::Outcome {
    use clap::Parser as _;
    let cli = Cli::try_parse_from(std::iter::once(&"crossfx").chain(args)).expect("parses");
    commands::run(app, &cli.commands())
}

#[test]
fn speed_rate_and_keep_pitch_are_read_and_refused_like_their_neighbours() {
    use crate::cli::PowerCommand;
    use clap::Parser as _;
    let parse = |args: &[&str]| {
        Cli::try_parse_from(std::iter::once(&"crossfx").chain(args))
            .map(|cli| cli.commands())
            .map_err(|err| err.to_string())
    };
    for args in [
        &["--speed-rate=0.8"][..],
        &["--speed_rate", "0.8"][..],
        &["--speed-rate= 0.8 "][..],
    ] {
        assert_eq!(parse(args).unwrap(), [Command::SpeedRate(0.8)], "{args:?}");
    }
    for (value, keep) in [
        ("on", PowerCommand::On),
        ("1", PowerCommand::On),
        ("OFF", PowerCommand::Off),
        ("0", PowerCommand::Off),
        ("toggle", PowerCommand::Toggle),
    ] {
        for option in ["--keep-pitch", "--keep_pitch"] {
            let commands = parse(&[&format!("{option}={value}")]).unwrap();
            assert_eq!(commands, [Command::KeepPitch(keep)], "{option} {value}");
        }
    }
    // The mode first, wherever it stands on the line.
    let mode_then_rate = [
        Command::SpeedMode(SpeedMode::Slowed),
        Command::SpeedRate(0.7),
    ];
    for args in [
        ["--speed-rate=0.7", "--speed-mode=slowed"],
        ["--speed-mode=slowed", "--speed-rate=0.7"],
    ] {
        assert_eq!(parse(&args).unwrap(), mode_then_rate);
    }
    for bad in [
        "", " ", "nan", "NaN", "inf", "-inf", "1,25", "1.25x", "fast",
    ] {
        let refusal = parse(&[&format!("--speed-rate={bad}")]).expect_err(bad);
        assert!(
            refusal.contains("a number such as 0.85 or 1.25"),
            "{refusal}"
        );
    }
    assert!(parse(&["--keep-pitch=yes"]).is_err());
    // Which mode the speed would be of is for the step to say.
    assert!(parse(&["--next-speed-mode", "--speed-rate=0.7"]).is_err());
    // Settings, silent like the others: at a start too, and no window.
    for command in [
        Command::SpeedRate(0.7),
        Command::KeepPitch(PowerCommand::On),
    ] {
        assert!(command.honoured_at_cold_start());
        assert_eq!(command.parity_class(), crossfx_core::ParityClass::Full);
    }
}

#[test]
fn the_command_line_sets_the_speed_of_the_mode_named_or_in_use() {
    let (mut app, _engine, _dir) = started();
    let rates = |app: &App| app.settings().speed_rates();
    // Normal has none, and nothing is changed by asking.
    let before = rates(&app);
    let outcome = line(&mut app, &["--speed-rate=0.8"]);
    assert!(outcome.failed);
    assert!(outcome.stderr.contains("Normal"), "{}", outcome.stderr);
    assert_eq!(rates(&app), before);

    let outcome = line(&mut app, &["--speed-rate=0.7", "--speed-mode=slowed"]);
    assert!(!outcome.failed, "{}", outcome.stderr);
    assert_eq!(app.speed_mode(), SpeedMode::Slowed);
    assert_eq!(rates(&app).slowed, 0.7);
    assert_eq!(rates(&app).slowed_reverb, before.slowed_reverb);
    // The mode in use, to the nearest step; the ends themselves are taken.
    for (typed, stored) in [("0.733", 0.73), ("0.5", 0.5), ("0.95", 0.95)] {
        assert!(!line(&mut app, &[&format!("--speed-rate={typed}")]).failed);
        assert_eq!(rates(&app).slowed, stored);
    }

    // Outside the range: refused with its ends, never moved to the nearest.
    for (rate, wide) in [("0.4", true), ("0.96", false), ("-1", false), ("0", false)] {
        let outcome = line(&mut app, &["--speed-rate", rate]);
        assert!(outcome.failed, "{rate}");
        let said = &outcome.stderr;
        assert!(said.contains("slowed goes from 0.5 to 0.95"), "{said}");
        assert!(said.ends_with(rate) != wide, "{said}");
        assert_eq!(said.contains("Wider speed range"), wide, "{said}");
        assert_eq!(rates(&app).slowed, 0.95, "{rate}");
    }
    assert!(!app.settings().speed_wide_range, "never turned on for it");

    // With the wider range on, up to its own ends.
    app.change_speed_extras(&SettingsAction::SetSpeedWideRange(true));
    assert!(!line(&mut app, &["--speed-rate=0.4"]).failed);
    assert_eq!(rates(&app).slowed, 0.4);
    let outcome = line(&mut app, &["--speed-rate=0.2"]);
    assert!(
        outcome.stderr.ends_with("from 0.25 to 0.95, not 0.2"),
        "{}",
        outcome.stderr
    );
    assert!(!line(&mut app, &["--speed-mode=speed", "--speed-rate=4"]).failed);
    assert_eq!(rates(&app).speed, 4.0);
}

#[test]
fn a_rate_that_is_not_a_number_is_refused_whoever_sends_it() {
    let (app, _engine, _dir) = started();
    for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(app.check_speed_rate(SpeedMode::Speed, rate).is_err());
    }
}

#[test]
fn the_command_line_keeps_the_pitch_and_hidden_modes_refuse_it_once() {
    let (mut app, _engine, _dir) = started();
    let kept = |app: &App| app.settings().speed_keep_pitch;
    for (value, on) in [
        ("on", true),
        ("on", true),
        ("toggle", false),
        ("toggle", true),
        ("0", false),
    ] {
        let outcome = line(&mut app, &[&format!("--keep-pitch={value}")]);
        assert_eq!((outcome.failed, outcome.stdout.as_str()), (false, ""));
        assert!(outcome.window.is_empty());
        assert_eq!(kept(&app), on, "{value}");
    }
    app.set_speed_modes_off(true);
    let before = app.settings().clone();
    let outcome = line(
        &mut app,
        &["--speed-mode=slowed", "--speed-rate=0.7", "--keep-pitch=on"],
    );
    assert!(outcome.failed);
    assert_eq!(outcome.stderr, SPEED_MODES_HIDDEN, "said once");
    assert_eq!(app.settings(), &before);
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

// ------------------------------------------------------------------------- review round 1

/// `K`, `S`, `E` and a live install nonce reach no status, no `--watch` line and no D-Bus answer
/// (`GetStatus` is the JSON document): §8.1, fix r-2; review finding pa12.
#[test]
fn no_secret_and_no_live_nonce_reaches_status_watch_or_d_bus() {
    let (mut app, _engine, _dir) = started();
    let file = BrowserFile::new().unwrap();
    let secrets = file.secrets().clone();
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    let _ = app.drain_events();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    app.set_reverb_strength(70);
    let url = app
        .browser_link(crate::browser::NonceKind::Install)
        .unwrap();
    let nonce = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(nonce.len(), 32, "{url}");
    let key = secrets.key().to_owned();
    poll(&app, &key, "f1", 0, 1);
    std::thread::sleep(Duration::from_millis(50));
    app.poll_browser(Instant::now() + Duration::from_secs(5));
    let mut said = vec![
        commands::status_json(&app),
        commands::run(&mut app, &[Command::Status { json: false }]).stdout,
        format!("{:?}", app.browser_status()),
    ];
    for event in app.drain_events() {
        said.push(event.to_json(0));
        said.push(event.to_plain());
    }
    assert!(said.len() > 3, "the stream said something");
    for text in &said {
        for (name, secret) in [
            ("K", secrets.key()),
            ("S", secrets.proof()),
            ("E", secrets.events()),
            ("the nonce", nonce.as_str()),
        ] {
            assert!(!text.contains(secret), "{name} in {text}");
        }
    }
    app.stop_the_browser_server();
}

/// Choosing Normal leaves the server listening a moment, so that a quick pass through Normal
/// neither closes the port nor makes the next mode wait for the stop on the GUI thread; hiding
/// the speed modes still stops it at once (review findings pb6, pa7).
#[test]
fn normal_lets_the_server_linger_and_hiding_stops_it_at_once() {
    let (mut app, _engine, _dir, _key) = serving();
    app.browser.host.as_mut().unwrap().linger = Duration::from_secs(10);
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let addr = app.browser_address().unwrap();
    app.set_speed_mode(SpeedMode::Original).unwrap();
    assert_eq!(app.browser_address(), Some(addr), "still listening");
    let due = app
        .speed_deadline()
        .expect("the linger's end is a deadline");
    assert!(due <= Instant::now() + Duration::from_secs(10));
    let started = Instant::now();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "no stop waited for"
    );
    assert_eq!(
        app.browser_address(),
        Some(addr),
        "the same server, the same port"
    );
    // Normal again, and the linger runs out.
    app.set_speed_mode(SpeedMode::Original).unwrap();
    app.poll_browser(Instant::now() + Duration::from_secs(11));
    assert!(app.browser_address().is_none(), "stopped after the linger");
    // Hidden: no linger.
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert!(app.browser_address().is_some());
    app.set_speed_modes_off(true);
    assert!(app.browser_address().is_none());
    app.stop_the_browser_server();
}

/// A start while the last server is still stopping on its thread does not wait for it: it comes
/// back once that thread is done (pb6).
#[test]
fn a_start_during_a_background_stop_never_blocks() {
    let (mut app, _engine, _dir, _key) = serving();
    {
        let host = app.browser.host.as_mut().unwrap();
        host.stop_in_background = true;
        host.stop_grace = Duration::from_millis(600);
    }
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.set_speed_mode(SpeedMode::Original).unwrap();
    assert!(app.browser.stopping.is_some(), "stopping in the background");
    let started = Instant::now();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the GUI thread did not wait"
    );
    assert!(app.browser_address().is_none(), "not yet");
    assert!(
        app.speed_deadline().is_some(),
        "it comes back for the start"
    );
    let until = Instant::now() + Duration::from_secs(5);
    while app.browser_address().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        app.poll_browser(Instant::now());
    }
    assert!(
        app.browser_address().is_some(),
        "started once the stop was done"
    );
    app.stop_the_browser_server();
}

/// `browser.toml` held at start: its facts unread mean "a script may have been seen", so the
/// server is wanted even in Normal, and its start reads the file again (pb3).
#[test]
fn unread_facts_keep_the_server_wanted() {
    let (mut app, _engine, _dir) = started();
    let file = BrowserFile::new().unwrap();
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    assert!(!app.browser_server_wanted(), "Normal, no script seen");
    app.browser.facts_unread = true;
    assert!(app.browser_server_wanted());
    app.refresh_speed();
    assert!(app.browser_address().is_some(), "started for the file");
    assert!(!app.browser.facts_unread, "the start read it");
    app.refresh_speed();
    assert!(
        app.browser_address().is_some(),
        "an earlier run's file: a script installed then may still connect"
    );
    app.stop_the_browser_server();
}

/// A script installed in an earlier run that had not connected before CrossFX quit: the file the
/// server wrote then keeps the next run listening in Normal, so that the script's first page
/// connects it. With no file nothing listens, and nothing is written.
#[test]
fn a_script_asked_for_in_an_earlier_run_can_still_connect() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let path = dir.path().join("browser.toml");
    let run = || {
        let (mut app, engine, scratch) = started();
        app.browser.host = Some(Host {
            ports: Some(vec![0]),
            file_path: Some(path.clone()),
            memory: None,
            waker: None,
            stop_grace: Duration::from_millis(50),
            linger: Duration::ZERO,
            stop_in_background: false,
            open_urls: false,
        });
        app.read_browser_facts();
        app.refresh_speed();
        (app, engine, scratch)
    };
    let (mut app, _engine, _scratch) = run();
    assert!(app.browser_address().is_none(), "never asked for: no port");
    assert!(!path.exists());
    app.install_browser_script().expect("a link");
    app.stop_the_browser_server();

    let (mut app, _engine, _scratch) = run();
    assert_eq!(app.speed_mode(), SpeedMode::Original);
    assert_eq!(app.browser_status().script_seen, 0);
    assert!(app.browser_address().is_some(), "listening for the script");
    // The modes stay greyed until it connects; hidden, nothing listens.
    assert!(app.tray_speed().script_missing);
    app.set_speed_modes_off(true);
    assert!(app.browser_address().is_none());
    app.stop_the_browser_server();
}

/// A start that fails for a thread or the random source is no busy port (pa10, pb7): the failure
/// goes through the same mapping `start_browser_server` uses (review finding N3).
#[test]
fn a_failed_start_is_not_reported_as_busy_ports() {
    let (mut app, _engine, _dir) = started();
    let file = BrowserFile::new().unwrap();
    app.serve_the_browser_for_tests(vec![0], file, Duration::from_millis(100));
    app.browser.facts.script_seen = 1;
    app.browser_start_failed(&StartError::Io(std::io::Error::other("no thread")));
    assert_eq!(app.browser_status().error.as_deref(), Some("start_failed"));
    assert!(app.browser.retry_at.is_some(), "tried again later");
    assert!(
        app.speed_deadline().is_some(),
        "the retry wakes the controller"
    );
    app.browser_start_failed(&StartError::PortsBusy);
    assert_eq!(app.browser_status().error.as_deref(), Some("ports_busy"));
    app.stop_the_browser_server();
}

/// No output lane wins over the original FxSound (whose warning, with the lane off, may be long
/// stale), and the warning is recognised in a language other than the current one (pb9).
#[test]
fn no_output_lane_wins_over_a_stale_original_fxsound() {
    let (mut app, engine, _dir) = started();
    let russian = crossfx_core::i18n::LANGUAGES
        .iter()
        .find(|language| language.code == "ru")
        .unwrap();
    let message = crossfx_core::i18n::Catalogue::for_language(russian)
        .get(crossfx_audio::ORIGINAL_FXSOUND_RUNNING)
        .expect("translated")
        .to_owned();
    assert_ne!(message, crossfx_audio::ORIGINAL_FXSOUND_RUNNING);
    engine.feed(AudioToUi::Warning {
        direction: Some(OUT),
        message,
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::OriginalFxSound)
    );
    app.settings.set_lane_enabled(OUT, false);
    app.refresh_speed();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::NoOutputLane)
    );
}

/// The lane detached while the original FxSound runs, then attached again: the engine, which
/// remembers the original, says nothing new as the lane stands aside again, so the reason must
/// survive the detach (review finding R1).
#[test]
fn the_original_fxsound_survives_a_detach_and_a_reattach() {
    let (mut app, engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    let addr = app.browser_address().unwrap();
    engine.feed(AudioToUi::Warning {
        direction: Some(OUT),
        message: crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING),
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::OriginalFxSound)
    );
    app.detach_lane(OUT);
    app.refresh_speed();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::NoOutputLane),
        "detached: no lane"
    );
    // A device picked again: the lane is on and attaches, standing aside, playing nothing.
    app.settings.set_lane_enabled(OUT, true);
    engine.feed(AudioToUi::Attached {
        direction: OUT,
        node_name: Some("alsa_output.speakers".to_owned()),
    });
    app.poll_audio();
    assert_eq!(
        app.crossfx_reverb_unavailable(),
        Some(ReverbReason::OriginalFxSound),
        "standing aside again"
    );
    let body = state_until(addr, &key, |body| {
        body["reverb"]["crossfx_available"] == false
    });
    assert_eq!(body["reverb"]["crossfx_available"], false);
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off, "no Hall on a silent lane");
    // No engine at all: forgotten, as a new engine looks for the original afresh.
    app.engine = None;
    app.refresh_speed();
    assert!(!app.browser.original_running);
    app.stop_the_browser_server();
}

// ------------------------------------------------------- the window, the menus and the trays (WP6)

/// The power as asked, through the window's own toggle.
fn power(app: &mut App, on: bool) {
    if app.state.power != on {
        app.handle(&[UiAction::TogglePower]);
    }
}

#[test]
fn the_tray_badge_shows_exactly_while_remembering_and_the_mode_in_effect_is_not_normal() {
    use crossfx_ui::speed::SpeedBadge;
    // remember × mode × power × parity × opt-out (design §8.1, fix r-12; answers 9.5 and 9.N3 a).
    for remember in [false, true] {
        for mode in SpeedMode::ALL {
            for on in [true, false] {
                for parity in WindowsParity::ALL {
                    for off in [false, true] {
                        let (mut app, _engine, _dir) = started();
                        app.browser.facts.script_seen = 1;
                        app.handle(&[UiAction::SetSpeedRemember(remember)]);
                        app.handle(&[UiAction::SetSpeedMode(mode)]);
                        power(&mut app, on);
                        app.settings.windows_parity = parity;
                        app.handle(&[UiAction::SetSpeedModesShown(!off)]);
                        let hidden = off || parity.speed_modes_hidden();
                        let expected = match mode {
                            _ if !remember || !on || hidden => None,
                            SpeedMode::Original => None,
                            SpeedMode::Slowed | SpeedMode::SlowedReverb => Some(SpeedBadge::Down),
                            SpeedMode::Speed => Some(SpeedBadge::Up),
                        };
                        let tray = app.tray_state();
                        let case = format!(
                            "remember {remember}, {mode}, power {on}, {parity:?}, opt-out {off}"
                        );
                        assert_eq!(tray.badge(), expected, "{case}");
                        assert_eq!(tray.speed.hidden, hidden, "{case}");
                        assert_eq!(tray.speed.mode, mode, "{case}: the choice is kept");
                        // The window shows the same.
                        assert_eq!(app.state.speed_mode, mode, "{case}");
                        assert_eq!(app.state.speed_mode_remember, remember, "{case}");
                        assert_eq!(app.state.speed_modes_hidden, hidden, "{case}");
                        assert_eq!(
                            app.state.speed_effective,
                            app.effective_speed_mode(),
                            "{case}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn with_remembering_on_normal_takes_the_badge_away_at_once_and_another_mode_brings_it_back() {
    use crossfx_ui::speed::SpeedBadge;
    let (mut app, _engine, _dir) = started();
    app.browser.facts.script_seen = 1;
    app.handle(&[UiAction::SetSpeedRemember(true)]);
    assert_eq!(app.tray_state().badge(), None, "Normal: no badge");
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(app.tray_state().badge(), Some(SpeedBadge::Down));
    // The tray is redrawn for it: the event that says the mode touches the tray.
    let events = app.drain_events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AppEvent::SpeedMode { .. }) && event.touches_tray()),
        "{events:?}"
    );
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Original)]);
    assert_eq!(app.tray_state().badge(), None);
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Speed)]);
    assert_eq!(app.tray_state().badge(), Some(SpeedBadge::Up));
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::SlowedReverb)]);
    assert_eq!(app.tray_state().badge(), Some(SpeedBadge::Down));
    // Remembering off: never a badge, the tooltip alone says the mode.
    app.handle(&[UiAction::SetSpeedRemember(false)]);
    let tray = app.tray_state();
    assert_eq!(tray.badge(), None);
    assert!(
        tray.tooltip()
            .contains("Speed mode: Slowed + Reverb, 0.85×")
    );
}

#[test]
fn the_window_shows_what_each_speed_action_set() {
    let (mut app, _engine, _dir) = started();
    app.browser.facts.script_seen = 1;
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Speed)]);
    assert_eq!(app.state.speed_mode, SpeedMode::Speed);
    assert_eq!(app.state.speed_effective, SpeedMode::Speed);
    app.handle(&[UiAction::SetSpeedRate(SpeedMode::Speed, 1.333)]);
    assert_eq!(app.state.speed_rates.rate(SpeedMode::Speed), Some(1.33));
    assert_eq!(
        app.settings.speed_rates().rate(SpeedMode::Speed),
        Some(1.33)
    );
    // A rate of a mode that is not selected is kept for it.
    app.handle(&[UiAction::SetSpeedRate(SpeedMode::Slowed, 0.6)]);
    assert_eq!(app.state.speed_rates.rate(SpeedMode::Slowed), Some(0.6));
    app.handle(&[UiAction::SetReverbStrength(72)]);
    assert_eq!(
        app.state.reverb_strength.percent(),
        70,
        "snapped to the step"
    );
    // A type comes with its own sliders, as in Settings ▸ Browser, and the window shows it.
    app.handle(&[UiAction::SetReverbAlgorithm(
        crossfx_core::ReverbAlgorithm::Plate,
    )]);
    assert_eq!(
        app.settings.reverb_config(),
        crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Plate)
    );
    assert_eq!(
        app.state.reverb_algorithm,
        crossfx_core::ReverbAlgorithm::Plate
    );
    app.handle(&[UiAction::SetSpeedRemember(true)]);
    assert!(app.state.speed_mode_remember);
    app.handle(&[UiAction::SetSpeedModesShown(false)]);
    assert!(app.state.speed_modes_hidden);
    assert_eq!(app.state.speed_effective, SpeedMode::Original);
    // Hidden, a mode is refused, and the window keeps the one chosen before.
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(app.state.speed_mode, SpeedMode::Speed);
    app.handle(&[UiAction::SetSpeedModesShown(true)]);
    assert_eq!(app.state.speed_effective, SpeedMode::Speed);
    // The power off: Normal in effect, the choice kept.
    power(&mut app, false);
    assert_eq!(app.state.speed_effective, SpeedMode::Original);
    assert_eq!(app.state.speed_mode, SpeedMode::Speed);
    // The tray's quick value: the rate of the mode it was drawn for.
    power(&mut app, true);
    app.handle_tray(crate::tray::TrayCommand::SetSpeedRate(
        SpeedMode::Speed,
        115,
    ));
    assert_eq!(app.state.speed_rates.rate(SpeedMode::Speed), Some(1.15));
    app.handle_tray(crate::tray::TrayCommand::SetSpeedMode(SpeedMode::Original));
    assert_eq!(app.state.speed_mode, SpeedMode::Original);
}

#[test]
fn a_mode_chosen_with_no_script_ever_seen_says_once_after_ten_seconds_that_one_is_needed() {
    use crossfx_ui::state::NoticeLink;
    let (mut app, _engine, _dir) = started();
    let chosen = Instant::now();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let due = app.speed_deadline().expect("the notice is due");
    assert!(due >= chosen + SCRIPT_NOTICE_WAIT, "{due:?}");
    app.refresh_speed_at(chosen + SCRIPT_NOTICE_WAIT - Duration::from_secs(1));
    assert_eq!(app.state.notification, None, "not before 10 s");
    app.refresh_speed_at(due);
    assert_eq!(app.state.notification.as_deref(), Some(SCRIPT_NEEDED));
    assert_eq!(app.state.notice_link, Some(NoticeLink::BrowserScript));
    assert!(app.drain_events().iter().any(|event| matches!(
        event,
        AppEvent::Notice { message } if message == SCRIPT_NEEDED
    )));
    // Once a run.
    app.state.dismiss_notification();
    app.set_speed_mode(SpeedMode::Original).unwrap();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    app.refresh_speed_at(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(app.state.notification, None);
}

#[test]
fn no_notice_comes_when_normal_is_back_or_a_script_was_seen() {
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.set_speed_mode(SpeedMode::Original).unwrap();
    app.refresh_speed_at(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(app.state.notification, None, "Normal again: nothing to say");

    let (mut app, _engine, _dir) = started();
    app.browser.facts.script_seen = 3;
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.refresh_speed_at(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(app.state.notification, None, "a script was seen before");

    // A frame that polls in the meantime is the script, connected.
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.browser.script_notice_at = Some(Instant::now());
    app.state.browser.frames = 1;
    app.speed_notices(Instant::now());
    assert_eq!(app.state.notification, None, "a frame polls");
}

#[test]
fn with_every_port_busy_the_ten_second_notice_says_so_rather_than_offer_an_install() {
    // Review ua5: «install the script» with «Установить скрипт…», whose link then failed, while
    // no script could connect because other programs held every port.
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let due = app.speed_deadline().expect("the notice is due");
    app.state.browser.ports_busy = true;
    app.speed_notices(due);
    let busy = crossfx_ui::speed::status_line(&app.state.browser);
    assert_eq!(
        busy,
        "The browser script cannot connect: all of CrossFX's ports are busy"
    );
    assert_eq!(app.state.notification.as_deref(), Some(busy.as_str()));
    assert_eq!(app.state.notice_link, None, "no link that cannot work");
    // Once a run, as the install notice.
    app.state.dismiss_notification();
    app.state.browser.ports_busy = false;
    app.set_speed_mode(SpeedMode::Original).unwrap();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    app.speed_notices(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(app.state.notification, None);
}

/// The window's mode, notice and notice link.
fn shown(app: &App) -> (SpeedMode, Option<&str>, Option<&NoticeLink>) {
    let state = &app.state;
    (
        state.speed_mode,
        state.notification.as_deref(),
        state.notice_link.as_ref(),
    )
}

/// What a click on a greyed mode says where no script ever connected: what it needs, and where
/// that is (finding o3 of 1.1.1).
const SCRIPT_NEEDED: &str = "To change the speed of players in the browser, install the browser \
     script\nMenu (the three lines next to the CrossFX name) > Settings > Browser > Install the \
     browser script…";

/// The owner's decision of 2026-12-07: without a script a click on a mode offers the script.
#[test]
fn a_greyed_mode_is_not_chosen_and_every_click_on_it_offers_the_script_at_once() {
    use crate::tray::TrayCommand;
    let offer = (
        SpeedMode::Original,
        Some(SCRIPT_NEEDED),
        Some(&NoticeLink::BrowserScript),
    );
    let (mut app, _engine, _dir, _key) = serving();
    assert!(app.tray_speed().script_missing);
    assert!(app.browser_address().is_none(), "nobody asked yet");
    for mode in [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb] {
        app.handle(&[UiAction::SetSpeedMode(mode)]);
        assert_eq!(shown(&app), offer, "{mode}");
        app.state.dismiss_notification();
    }
    app.handle_tray(TrayCommand::SetSpeedMode(SpeedMode::Speed));
    assert_eq!(shown(&app), offer, "a tray's menu drawn before");
    app.state.dismiss_notification();
    assert!(speed_events(&mut app).is_empty(), "no mode changed");
    // Nothing more comes ten seconds later, and the server waits for the script.
    app.refresh_speed_at(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(app.state.notification, None);
    assert!(app.browser_address().is_some());
    // The command line still chooses: shown as chosen, with the notice ten seconds later; another
    // mode is greyed beside it, and Normal is not.
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert_eq!(shown(&app), (SpeedMode::Slowed, None, None));
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Speed)]);
    assert_eq!(shown(&app), (SpeedMode::Slowed, offer.1, offer.2));
    app.state.dismiss_notification();
    app.refresh_speed_at(Instant::now() + SCRIPT_NOTICE_WAIT * 2);
    assert_eq!(shown(&app), (SpeedMode::Slowed, offer.1, offer.2));
    app.state.dismiss_notification();
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Original)]);
    assert_eq!(shown(&app), (SpeedMode::Original, None, None));
    // Hidden: a refusal, and no notice.
    app.handle(&[UiAction::SetSpeedModesShown(false)]);
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(shown(&app), (SpeedMode::Original, None, None));
    app.stop_the_browser_server();
}

#[test]
fn once_a_script_connects_the_modes_are_ordinary_buttons_without_a_restart() {
    let (mut app, _engine, _dir, key) = serving();
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert!(app.state.speed_mode_greyed(SpeedMode::Slowed));
    app.state.dismiss_notification();
    let _ = app.take_tray_refresh();
    let (_, since) = app
        .browser_versions()
        .expect("the click started the server");
    assert!(matches!(poll(&app, &key, "f1", since, 0), 200 | 204));
    refresh_until(&mut app, |browser| browser.frames > 0);
    for mode in SpeedMode::ALL {
        assert!(!app.state.speed_mode_greyed(mode), "{mode}");
    }
    assert!(!app.tray_speed().script_missing);
    assert!(app.take_tray_refresh(), "the trays are drawn again");
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(shown(&app), (SpeedMode::Slowed, None, None));
    app.stop_the_browser_server();
}

#[test]
fn a_greyed_mode_with_every_port_busy_says_so_and_a_later_click_offers_the_script() {
    let held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let (mut app, _engine, _dir) = started();
    app.serve_the_browser_for_tests(
        vec![port],
        BrowserFile::new().unwrap(),
        Duration::from_millis(100),
    );
    let busy = "The browser script cannot connect: all of CrossFX's ports are busy";
    for _ in 0..2 {
        app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
        assert_eq!(shown(&app), (SpeedMode::Original, Some(busy), None));
        app.state.dismiss_notification();
    }
    drop(held);
    // Not only at the next retry: the click looks again.
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(
        shown(&app),
        (
            SpeedMode::Original,
            Some(SCRIPT_NEEDED),
            Some(&NoticeLink::BrowserScript)
        )
    );
    app.stop_the_browser_server();
}

#[test]
fn a_browser_toml_not_read_yet_greys_nothing() {
    let (mut app, _engine, _dir) = started();
    app.browser.facts_unread = true;
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert!(!app.tray_speed().script_missing);
    assert_eq!(shown(&app), (SpeedMode::Slowed, None, None));
}

#[test]
fn the_trays_install_row_opens_a_link_and_its_failure_is_said() {
    let (mut app, _engine, _dir) = started();
    assert!(!app.install_browser_script_or_say(), "no server here");
    assert_eq!(
        app.state.notification.as_deref(),
        Some("Could not open the link")
    );
    let (mut app, _engine, _dir, _key) = serving();
    app.handle_tray(crate::tray::TrayCommand::InstallBrowserScript);
    assert_eq!(app.state.notification, None);
    // The server waits for the script for the rest of the run, not for the link's ten minutes.
    assert!(app.browser.script_awaited && app.browser_address().is_some());
    app.stop_the_browser_server();
}

#[test]
fn an_older_script_polling_says_once_that_a_new_version_is_there() {
    use crossfx_ui::state::{NoticeLink, SCRIPT_UPDATE_NOTICE};
    let (mut app, _engine, _dir) = started();
    app.state.browser.script = 5;
    app.state.browser.oldest_script = Some(5);
    app.speed_notices(Instant::now());
    assert_eq!(app.state.notification, None, "the served revision polls");
    app.state.browser.oldest_script = Some(4);
    app.speed_notices(Instant::now());
    assert_eq!(
        app.state.notification.as_deref(),
        Some(SCRIPT_UPDATE_NOTICE)
    );
    assert_eq!(app.state.notice_link, Some(NoticeLink::BrowserScriptUpdate));
    app.state.dismiss_notification();
    app.speed_notices(Instant::now());
    assert_eq!(app.state.notification, None, "once a run");
}

#[test]
fn the_notices_link_opens_an_install_link_and_says_so_when_it_cannot() {
    use crossfx_ui::state::NoticeLink;
    // No server here (not the primary instance): the link cannot be made, which the window
    // says in words of the user's language.
    let (mut app, _engine, _dir) = started();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::BrowserScript)]);
    assert_eq!(
        app.state.notification.as_deref(),
        Some("Could not open the link")
    );
    // With a server: an install link, and nothing to say (the test host opens no browser).
    let (mut app, _engine, _dir, _key) = serving();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::BrowserScriptUpdate)]);
    assert_eq!(app.state.notification, None);
    assert!(app.state.browser.listening);
    app.stop_the_browser_server();
}

#[test]
fn the_window_reads_the_scripts_counts_and_the_reverbs_trouble() {
    use crossfx_ui::state::SpeedReverbTrouble;
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    assert!(app.state.browser.listening);
    assert_eq!(app.state.browser.frames, 0);
    let (_, since) = app.browser_versions().unwrap();
    assert_eq!(poll(&app, &key, "f1", since, 2), 200);
    // The counts reach the window at the next refresh.
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.state.browser.playing == 0 && Instant::now() < deadline {
        app.refresh_speed();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.state.browser.frames, 1);
    assert_eq!(app.state.browser.playing, 2);
    assert_eq!(app.state.browser.script_seen, app.state.browser.script);
    assert_eq!(app.state.browser.reverb_trouble, None);
    // No engine: no output lane, said in the window's words.
    app.engine = None;
    app.refresh_speed();
    assert_eq!(
        app.state.browser.reverb_trouble,
        Some(SpeedReverbTrouble::NoOutputLane)
    );
    app.stop_the_browser_server();
}

/// N16-1: the selector's tooltip, Settings ▸ Browser and `--status` agree on whether the reverb is
/// asked for, in the mode or by a site's rule, and so on saying why it cannot sound.
#[test]
fn a_site_rules_reverb_is_asked_for_in_the_window_as_in_the_status() {
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    let (mut app, _engine, _dir) = started();
    let mut pane = app.settings_state();
    app.engine = None;
    app.refresh_speed();
    let trouble = "Reverb unavailable: CrossFX has no output device";
    let said = |app: &App, pane: &crossfx_ui::dialogs::settings::SettingsState| {
        let status = app.reverb_state().0 != crate::app::speed::ReverbState::Off;
        let asked = app.state.browser.reverb_asked;
        assert_eq!(asked, status, "--status");
        assert_eq!(asked, pane.settings.speed_reverb_asked(), "Settings");
        let lines = crossfx_ui::speed::status_lines(&app.state);
        assert_eq!(asked, lines.iter().any(|line| line == trouble), "{lines:?}");
        asked
    };
    assert!(!said(&app, &pane));
    app.handle_settings(
        &A::AddSiteRule {
            site: "a.example".to_owned(),
            mode: SpeedMode::SlowedReverb,
            hundredths: None,
        },
        &mut pane,
    );
    app.refresh_speed();
    assert_eq!(app.state.speed_mode, SpeedMode::Original);
    assert!(said(&app, &pane));
    app.settings.speed_site_rules = Default::default();
    pane.settings.speed_site_rules = Default::default();
    app.refresh_speed();
    assert!(!said(&app, &pane));
    app.set_speed_mode(SpeedMode::SlowedReverb).unwrap();
    pane.settings.speed_mode = SpeedMode::SlowedReverb;
    assert!(said(&app, &pane));
}

// ------------------------------------------------------------------------ Settings ▸ Browser

/// One frame's poll by a script in the manager `handler`, one player playing at our rate.
fn poll_from(app: &App, key: &str, frame: &str, version: u64, handler: &str) -> u16 {
    let addr = app.browser_address().expect("the server listens");
    let instance = app.browser_instance().expect("the server listens");
    get(
        addr,
        &format!(
            "/v1/state?c={frame}&v={version}&i={instance}&m=1&p=1&r=0&q=0&x=0&t=1\
             &h={handler}&e=chromium&j=0&w=page&o=0&s={rev}&d=0&k=1",
            rev = crate::browser::script::SCRIPT_REV
        ),
        key,
    )
    .0
}

/// Refresh until `done` holds of the window's summary, for at most 5 s.
fn refresh_until(app: &mut App, done: impl Fn(&crossfx_ui::state::BrowserSummary) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(&app.state.browser) && Instant::now() < deadline {
        app.refresh_speed();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_browser_panes_speed_settings_reach_the_controller_and_the_pane_follows() {
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    let (mut app, _engine, _dir) = started();
    app.browser.facts.script_seen = 1;
    let mut pane = app.settings_state();
    assert_eq!(
        pane.picked_speed_mode(),
        SpeedMode::Slowed,
        "Normal: Slowed"
    );

    app.handle_settings(
        &A::SetSpeedRate {
            mode: SpeedMode::Slowed,
            hundredths: 80,
        },
        &mut pane,
    );
    assert_eq!(
        app.settings.speed_rates().rate(SpeedMode::Slowed),
        Some(0.8)
    );
    assert_eq!(app.state.speed_rates.rate(SpeedMode::Slowed), Some(0.8));
    assert_eq!(
        pane.settings.speed_rates().rate(SpeedMode::Slowed),
        Some(0.8)
    );

    app.handle_settings(&A::SetReverbStrength(70), &mut pane);
    assert_eq!(app.settings.reverb_strength().percent(), 70);
    assert_eq!(pane.settings.reverb_strength().percent(), 70);

    app.handle_settings(&A::SetSpeedRemember(true), &mut pane);
    assert!(app.settings.speed_mode_remember && pane.settings.speed_mode_remember);

    app.handle_settings(&A::PickSpeedMode(SpeedMode::Speed), &mut pane);
    assert_eq!(pane.picked_speed_mode(), SpeedMode::Speed);
    assert_eq!(
        app.settings.speed_mode,
        SpeedMode::Original,
        "a pick selects nothing"
    );

    app.handle_settings(&A::SetSpeedModesShown(false), &mut pane);
    assert!(app.settings.speed_modes_off && pane.settings.speed_modes_off);
    assert!(app.state.speed_modes_hidden);
    app.handle_settings(&A::SetSpeedModesShown(true), &mut pane);
    assert!(!pane.settings.speed_modes_off);

    // What the selector, a tray or the command line change under the open pane shows in it.
    app.handle(&[
        UiAction::SetSpeedMode(SpeedMode::Speed),
        UiAction::SetSpeedRate(SpeedMode::Speed, 1.3),
    ]);
    app.refresh_settings_state(&mut pane);
    assert_eq!(pane.settings.speed_mode, SpeedMode::Speed);
    assert_eq!(
        pane.settings.speed_rates().rate(SpeedMode::Speed),
        Some(1.3)
    );
    assert_eq!(pane.browser, app.state.browser);
}

#[test]
fn the_browser_panes_buttons_say_in_the_pane_what_they_came_to() {
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    // No server in this process (a second instance, or a test): no link, and the pane says so.
    let (mut app, _engine, _dir) = started();
    let mut pane = app.settings_state();
    app.handle_settings(&A::CopyBrowserLink, &mut pane);
    assert_eq!(pane.browser_clipboard, None);
    assert_eq!(
        pane.browser_message.as_deref(),
        Some("Could not open the link")
    );
    app.handle_settings(&A::CheckBrowserScript, &mut pane);
    assert_eq!(
        pane.browser_message.as_deref(),
        Some("Could not open the link")
    );

    // Serving: «Скопировать ссылку» hands the window a landing-page link and says so; «Проверить»
    // and the install button open theirs (the test host opens no browser) and say nothing.
    let (mut app, _engine, _dir, _key) = serving();
    let mut pane = app.settings_state();
    app.handle_settings(&A::CopyBrowserLink, &mut pane);
    let link = pane.browser_clipboard.take().expect("a link to copy");
    assert!(link.starts_with("http://127.0.0.1:"), "{link}");
    assert!(link.contains("/install/"), "{link}");
    assert_eq!(pane.browser_message.as_deref(), Some("Link copied"));
    // The server the link started is the connection the line met: the next frame keeps it.
    app.refresh_settings_state(&mut pane);
    assert_eq!(pane.browser_message.as_deref(), Some("Link copied"));
    assert!(pane.browser_message_at.is_some());
    app.handle_settings(&A::CheckBrowserScript, &mut pane);
    assert_eq!(pane.browser_message, None);
    app.handle_settings(&A::InstallBrowserScript, &mut pane);
    assert_eq!(pane.browser_message, None);

    // Hidden, no link at all.
    app.handle_settings(&A::SetSpeedModesShown(false), &mut pane);
    app.handle_settings(&A::CopyBrowserLink, &mut pane);
    assert_eq!(pane.browser_clipboard, None);
    assert_eq!(
        pane.browser_message.as_deref(),
        Some("Could not open the link")
    );
    app.stop_the_browser_server();
}

#[test]
fn a_scriptcat_frame_brings_the_note_while_scriptcat_is_not_official() {
    use crate::browser::managers::{ManagerStatus, SCRIPTCAT_STATUS};
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    assert_eq!(
        app.state.browser.managers,
        crate::browser::managers::recommended(SCRIPTCAT_STATUS, &crossfx_core::i18n::tr)
    );
    assert!(!app.state.browser.scriptcat_unofficial);
    let (_, since) = app.browser_versions().unwrap();
    assert!(matches!(
        poll_from(&app, &key, "f1", since, "scriptcat"),
        200 | 204
    ));
    refresh_until(&mut app, |browser| browser.frames > 0);
    assert_eq!(app.state.browser.frames, 1);
    assert_eq!(
        app.state.browser.scriptcat_unofficial,
        matches!(
            SCRIPTCAT_STATUS,
            ManagerStatus::ShouldWork | ManagerStatus::Unchecked
        )
    );
    app.stop_the_browser_server();
}

#[test]
fn a_lost_key_asks_for_the_script_again_until_a_frame_polls_with_the_new_one() {
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    app.browser.key_lost = true;
    app.refresh_speed();
    assert!(app.state.browser.key_lost);
    let (_, since) = app.browser_versions().unwrap();
    assert!(matches!(
        poll_from(&app, &key, "f1", since, "violentmonkey"),
        200 | 204
    ));
    refresh_until(&mut app, |browser| browser.frames > 0);
    assert!(!app.state.browser.key_lost);
    // And it stays so when the frames are gone.
    app.refresh_speed();
    assert!(!app.browser.key_lost);
    app.stop_the_browser_server();
}

/// `--next-speed-mode` and the keyboard shortcut step by the window's rules.
#[test]
fn the_next_speed_mode_offers_the_script_until_one_connects_and_then_goes_round() {
    use crossfx_core::HotkeyCommand;
    struct Delivered(crossbeam_channel::Sender<String>);
    impl crate::notify::Sink for Delivered {
        fn deliver(&mut self, message: &crate::notify::Message, _: Option<u32>) -> Option<u32> {
            let _ = self.0.send(message.body.clone());
            Some(1)
        }
    }
    let (mut app, _engine, _dir, key) = serving();
    let (tx, toasts) = crossbeam_channel::unbounded();
    app.notifier = crate::notify::Notifier::with_sink(false, Delivered(tx));
    app.notifications_armed = true;
    let next = |app: &mut App| {
        let outcome = commands::run_hotkey(app, HotkeyCommand::NextSpeedMode);
        assert!(!outcome.failed, "{}", outcome.stderr);
    };
    // With no window up the toast is the answer.
    next(&mut app);
    assert_eq!(
        shown(&app),
        (
            SpeedMode::Original,
            Some(SCRIPT_NEEDED),
            Some(&NoticeLink::BrowserScript)
        )
    );
    let patience = Duration::from_secs(5);
    assert_eq!(toasts.recv_timeout(patience).as_deref(), Ok(SCRIPT_NEEDED));
    app.state.dismiss_notification();
    let (_, since) = app.browser_versions().expect("the server listens");
    assert!(matches!(poll(&app, &key, "f1", since, 0), 200 | 204));
    refresh_until(&mut app, |browser| browser.frames > 0);
    next(&mut app);
    assert_eq!(app.speed_mode(), SpeedMode::Slowed);
    assert_eq!(
        toasts.recv_timeout(patience).as_deref(),
        Ok("Speed mode: Slowed")
    );
    // A window on screen shows the mode itself.
    app.set_window_shown(true);
    for mode in [
        SpeedMode::Speed,
        SpeedMode::SlowedReverb,
        SpeedMode::Original,
    ] {
        next(&mut app);
        assert_eq!(app.speed_mode(), mode);
    }
    assert!(toasts.recv_timeout(Duration::from_millis(100)).is_err());
    app.set_speed_modes_off(true);
    assert!(commands::run_hotkey(&mut app, HotkeyCommand::NextSpeedMode).failed);
    app.stop_the_browser_server();
}

// ---- the script that does not answer, and the one just fetched (findings o4, o5) ---------------

/// What the engine was asked about browsers since the last look.
fn asked_of_browsers(engine: &FakeEngine) -> Vec<bool> {
    engine
        .take_sent()
        .into_iter()
        .filter_map(|message| match message {
            UiToAudio::WatchBrowsers(watch) => Some(watch),
            _ => None,
        })
        .collect()
}

/// [`serving`], after a script has connected once, at a time when the engine looks for browsers.
fn left_by_its_script() -> (App, FakeEngine, tempfile::TempDir, String, Instant) {
    let (mut app, engine, dir, key) = serving();
    app.browser.script_awaited = true;
    app.refresh_speed();
    let (_, since) = app.browser_versions().expect("the server listens");
    assert!(matches!(poll(&app, &key, "f1", since, 0), 200 | 204));
    refresh_until(&mut app, |browser| browser.frames > 0);
    assert!(!app.state.browser.script_missing());
    let _ = engine.take_sent();
    let now = Instant::now() + Duration::from_secs(60);
    app.poll_audio_at(now);
    assert_eq!(asked_of_browsers(&engine), [true]);
    (app, engine, dir, key, now)
}

#[test]
fn a_script_that_does_not_answer_greys_the_modes_until_one_does() {
    use crate::tray::TrayCommand;
    use crossfx_ui::state::SCRIPT_SILENT_NOTICE;
    let (mut app, engine, _dir, key, now) = left_by_its_script();
    let _ = app.take_tray_refresh();
    app.browser.watch.audible(true, now);
    assert_eq!(app.speed_deadline(), Some(now + watch::SILENT_AFTER));
    app.poll_audio_at(now + Duration::from_secs(14));
    assert!(!app.tray_speed().script_missing);
    app.poll_audio_at(now + watch::SILENT_AFTER);
    assert!(app.tray_speed().script_missing);
    assert!(app.take_tray_refresh(), "the trays are drawn again");
    assert_eq!(app.state.notification, None, "Normal: nothing is said");
    // The status says it, in both forms.
    let status = commands::SpeedModeStatus::of(&app);
    assert!(status.browser.script_silent);
    assert!(
        serde_json::to_string(&status)
            .unwrap()
            .contains("\"script_silent\":true")
    );
    assert!(
        status
            .line()
            .unwrap()
            .ends_with("the script does not answer")
    );
    // A click, a tray's command and the next mode behave as for a script that never connected.
    let offer = (
        SpeedMode::Original,
        Some(SCRIPT_SILENT_NOTICE),
        Some(&NoticeLink::BrowserScript),
    );
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    assert_eq!(shown(&app), offer);
    app.state.dismiss_notification();
    app.handle_tray(TrayCommand::SetSpeedMode(SpeedMode::Speed));
    assert_eq!(shown(&app), offer);
    app.state.dismiss_notification();
    app.next_speed_mode().unwrap();
    assert_eq!(shown(&app), offer);
    app.state.dismiss_notification();
    assert!(app.browser_address().is_some(), "the server goes on");
    // A page with the script: ordinary at once, with nothing but its first question.
    let (_, since) = app.browser_versions().unwrap();
    assert!(matches!(poll(&app, &key, "f2", since, 1), 200 | 204));
    let heard = app
        .browser
        .rx
        .recv_timeout(Duration::from_secs(5))
        .expect("told at once");
    assert_eq!(heard, BrowserEvent::ScriptHeard);
    app.refresh_speed();
    assert!(!app.tray_speed().script_missing);
    assert_eq!(asked_of_browsers(&engine), [false]);
    app.stop_the_browser_server();
}

#[test]
fn a_mode_in_effect_that_changes_nothing_is_said_once_in_the_window() {
    use crossfx_ui::state::SCRIPT_SILENT_NOTICE;
    let (mut app, _engine, _dir, _key, now) = left_by_its_script();
    app.set_window_shown(true);
    app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
    // Nothing plays yet: the page may be opened later.
    app.poll_audio_at(now + Duration::from_secs(600));
    assert_eq!(shown(&app), (SpeedMode::Slowed, None, None));
    let now = now + Duration::from_secs(600);
    app.browser.watch.audible(true, now);
    app.poll_audio_at(now + Duration::from_secs(4));
    assert_eq!(app.state.notification, None);
    app.poll_audio_at(now + watch::TELL_AFTER);
    assert_eq!(
        shown(&app),
        (
            SpeedMode::Slowed,
            Some(SCRIPT_SILENT_NOTICE),
            Some(&NoticeLink::BrowserScript)
        )
    );
    app.state.dismiss_notification();
    app.poll_audio_at(now + Duration::from_secs(60));
    assert_eq!(app.state.notification, None, "once");
    // Greyed by now, but for the one in use.
    assert!(app.state.speed_mode_greyed(SpeedMode::Speed));
    assert!(!app.state.speed_mode_greyed(SpeedMode::Slowed));
    app.stop_the_browser_server();
}

/// What goes to the desktop from now on.
fn toasts_of(app: &mut App) -> crossbeam_channel::Receiver<String> {
    struct Delivered(crossbeam_channel::Sender<String>);
    impl crate::notify::Sink for Delivered {
        fn deliver(&mut self, message: &crate::notify::Message, _: Option<u32>) -> Option<u32> {
            let _ = self.0.send(message.body.clone());
            Some(1)
        }
    }
    let (tx, toasts) = crossbeam_channel::unbounded();
    app.notifier = crate::notify::Notifier::with_sink(false, Delivered(tx));
    app.notifications_armed = true;
    toasts
}

#[test]
fn a_window_behind_the_browser_has_the_desktop_say_it_too_and_the_notice_goes_with_an_answer() {
    use crossfx_ui::state::SCRIPT_SILENT_NOTICE;
    for focused in [false, true] {
        let (mut app, _engine, _dir, key, now) = left_by_its_script();
        let toasts = toasts_of(&mut app);
        app.set_window_shown(true);
        app.handle(&[UiAction::SetSpeedMode(SpeedMode::Slowed)]);
        app.set_window_focused(focused);
        app.browser.watch.audible(true, now);
        let before = Instant::now();
        app.poll_audio_at(now + watch::TELL_AFTER);
        if focused {
            assert!(toasts.recv_timeout(Duration::from_millis(100)).is_err());
        } else {
            assert_eq!(
                toasts.recv_timeout(Duration::from_secs(5)).as_deref(),
                Ok(SCRIPT_SILENT_NOTICE)
            );
        }
        let (text, since) = app.state.notice_clock.clone().expect("in the window");
        assert_eq!(text, SCRIPT_SILENT_NOTICE);
        assert!(since + NOTICE_LIFETIME >= before + LONG_NOTICE);
        // The script answers: there is nothing left to do.
        let (_, since) = app.browser_versions().unwrap();
        assert!(matches!(poll(&app, &key, "f2", since, 1), 200 | 204));
        app.refresh_speed();
        assert_eq!(app.state.notification, None);
        assert_eq!(app.state.notice_link, None);
        app.stop_the_browser_server();
    }
}

#[test]
fn with_the_window_hidden_the_desktop_says_it_and_with_the_power_off_nobody_does() {
    use crossfx_ui::state::SCRIPT_SILENT_NOTICE;
    let (mut app, _engine, _dir, _key, now) = left_by_its_script();
    let toasts = toasts_of(&mut app);
    let patience = Duration::from_secs(5);
    // The keyboard shortcut, with no window up.
    app.next_speed_mode().unwrap();
    assert_eq!(
        toasts.recv_timeout(patience).as_deref(),
        Ok("Speed mode: Slowed")
    );
    app.browser.watch.audible(true, now);
    app.state.power = false;
    app.poll_audio_at(now + Duration::from_secs(10));
    assert!(toasts.try_recv().is_err(), "the mode is not in effect");
    app.state.power = true;
    app.poll_audio_at(now + Duration::from_secs(11));
    assert_eq!(
        toasts.recv_timeout(patience).as_deref(),
        Ok(SCRIPT_SILENT_NOTICE)
    );
    app.stop_the_browser_server();
}

#[test]
fn hiding_the_speed_modes_ends_the_silence_and_the_look_for_browsers() {
    let (mut app, engine, _dir, _key, now) = left_by_its_script();
    app.browser.watch.audible(true, now);
    app.poll_audio_at(now + watch::SILENT_AFTER);
    assert!(app.script_silent());
    app.handle(&[UiAction::SetSpeedModesShown(false)]);
    assert!(!app.script_silent());
    assert_eq!(asked_of_browsers(&engine), [false]);
}

#[test]
fn with_every_port_busy_a_silent_script_is_not_judged() {
    let held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let (mut app, engine, _dir) = started();
    let mut file = BrowserFile::new().unwrap();
    file.script_seen = 1;
    app.serve_the_browser_for_tests(vec![port], file, Duration::from_millis(100));
    app.poll_audio_at(Instant::now() + Duration::from_secs(60));
    assert_eq!(app.browser_status().error.as_deref(), Some("ports_busy"));
    assert!(asked_of_browsers(&engine).is_empty());
    assert!(!app.script_silent());
}

/// The install link's script, fetched as a manager does.
fn fetch_the_script(app: &mut App) {
    let url = app.browser_link(crate::browser::NonceKind::Link).unwrap();
    let addr = app.browser_address().unwrap();
    let path = url.split_once(&addr.to_string()).unwrap().1.to_owned();
    assert_eq!(get(addr, &format!("{path}crossfx.user.js"), "").0, 200);
    app.refresh_speed();
}

#[test]
fn after_the_manager_fetched_the_script_the_window_says_what_to_do_until_one_answers() {
    use crossfx_ui::state::SCRIPT_FETCHED_NOTICE;
    let (mut app, _engine, _dir, key) = serving();
    app.set_window_shown(true);
    fetch_the_script(&mut app);
    assert!(app.state.browser.script_fetched, "Settings > Browser");
    let fetched = Instant::now();
    app.poll_audio_at(fetched + Duration::from_secs(2));
    assert_eq!(app.state.notification, None);
    app.poll_audio_at(fetched + FETCHED_NOTICE_WAIT);
    assert_eq!(
        app.state.notification.as_deref(),
        Some(SCRIPT_FETCHED_NOTICE)
    );
    app.handle(&[UiAction::DismissNotice]);
    app.poll_audio_at(fetched + Duration::from_secs(60));
    assert_eq!(app.state.notification, None, "once");
    assert!(app.state.browser.script_fetched, "Settings still say it");
    let (_, since) = app.browser_versions().unwrap();
    assert!(matches!(poll(&app, &key, "f1", since, 1), 200 | 204));
    app.refresh_speed();
    assert!(!app.state.browser.script_fetched);

    // One that answers within three seconds has nothing said; with the window away it waits.
    fetch_the_script(&mut app);
    assert!(matches!(poll(&app, &key, "f1", since, 1), 200 | 204));
    app.poll_audio_at(Instant::now() + FETCHED_NOTICE_WAIT);
    assert_eq!(app.state.notification, None);
    app.set_window_shown(false);
    fetch_the_script(&mut app);
    let later = Instant::now() + FETCHED_NOTICE_WAIT * 2;
    app.poll_audio_at(later);
    assert_eq!(app.state.notification, None);
    app.set_window_shown(true);
    app.poll_audio_at(later);
    assert_eq!(
        app.state.notification.as_deref(),
        Some(SCRIPT_FETCHED_NOTICE)
    );
    // It is up as the script answers: done, so it goes.
    assert!(matches!(poll(&app, &key, "f1", since, 1), 200 | 204));
    app.refresh_speed();
    assert_eq!(app.state.notification, None);
    app.stop_the_browser_server();
}

#[test]
fn a_server_started_again_after_the_fetch_knows_the_first_answer() {
    let (mut app, _engine, _dir, key) = serving();
    app.browser.script_awaited = true;
    app.refresh_speed();
    let (_, since) = app.browser_versions().unwrap();
    for _ in 0..5 {
        assert!(matches!(poll(&app, &key, "f1", since, 1), 200 | 204));
    }
    fetch_the_script(&mut app);
    assert_eq!(app.browser.fetched.map(|fetched| fetched.current), Some(5));
    // The modes hidden and shown again: a new server, whose count starts at zero.
    app.handle(&[UiAction::SetSpeedModesShown(false)]);
    assert!(app.browser_address().is_none());
    app.handle(&[UiAction::SetSpeedModesShown(true)]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.browser_address().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        app.refresh_speed();
    }
    assert!(app.state.browser.script_fetched, "still to be confirmed");
    let (_, since) = app.browser_versions().expect("the server listens again");
    assert!(matches!(poll(&app, &key, "f2", since, 1), 200 | 204));
    app.refresh_speed();
    assert!(!app.state.browser.script_fetched);
    app.stop_the_browser_server();
}

/// The calibration in APO mode (1.3.0): the effect plays it, so it is supported; only an effect
/// that says now that it is older keeps it off, in the status and in the window.
#[test]
fn apo_mode_calibrates_unless_the_running_effect_is_an_older_one() {
    use crossfx_core::apo::{
        APO_BLOB_MINOR_V1_1, APO_BLOB_MINOR_V1_2, APO_BLOB_MINOR_V1_3, ApoAckState,
    };
    let (mut app, engine, _dir, _key) = serving();
    app.audio_mode = Some(apo_resolution());
    assert!(!app.apo_effect_outdated(), "nothing is known yet");
    assert!(
        app.calibration_measurement_availability()
            .sound_mode_supported
    );
    for (minor, fresh, outdated) in [
        (APO_BLOB_MINOR_V1_1, true, true),
        (APO_BLOB_MINOR_V1_1, false, false),
        (APO_BLOB_MINOR_V1_2, true, false),
    ] {
        engine.feed(apo_snapshot(
            apo_heartbeat(minor, ApoAckState::Processing),
            fresh,
            fresh,
        ));
        app.poll_audio();
        assert_eq!(app.apo_effect_outdated(), outdated, "{minor} {fresh}");
        let facts = app.calibration_measurement_availability();
        assert!(facts.sound_mode_supported);
        assert_eq!(facts.effect_outdated, outdated);
    }
    engine.feed(apo_snapshot(
        apo_heartbeat(APO_BLOB_MINOR_V1_1, ApoAckState::Processing),
        true,
        true,
    ));
    app.poll_audio();
    // One of 1.3.0 to 1.3.4 plays everything but the tuning by ear.
    for (minor, fresh, outdated) in [
        (APO_BLOB_MINOR_V1_2, true, true),
        (APO_BLOB_MINOR_V1_2, false, false),
        (APO_BLOB_MINOR_V1_3, true, false),
    ] {
        engine.feed(apo_snapshot(
            apo_heartbeat(minor, ApoAckState::Processing),
            fresh,
            fresh,
        ));
        app.poll_audio();
        assert_eq!(app.apo_tuning_outdated(), outdated, "{minor} {fresh}");
        assert!(!app.apo_effect_outdated());
    }
    engine.feed(apo_snapshot(
        apo_heartbeat(APO_BLOB_MINOR_V1_1, ApoAckState::Processing),
        true,
        true,
    ));
    app.poll_audio();
    assert!(app.apo_effect_outdated() && app.apo_tuning_outdated());
    app.audio_mode = None;
    assert!(
        !app.apo_effect_outdated() && !app.apo_tuning_outdated(),
        "another sound mode"
    );
}

/// The measurement is called unavailable while the sound does not go through CrossFX: the power
/// off, the original FxSound running, or an effect that passes this format through.
#[cfg(windows)]
#[test]
fn a_measurement_is_unavailable_while_the_effect_does_not_play() {
    use crossfx_core::apo::{APO_BLOB_MINOR_V1_2, ApoAckState};
    let (mut app, engine, _dir, _key) = serving();
    app.set_fxsound_process_running_for_tests(false);
    app.audio_mode = Some(apo_resolution());
    engine.feed(AudioToUi::CalibrationPlace(Some((
        "Speakers".to_owned(),
        String::new(),
    ))));
    let says = |app: &mut App, state, fresh| {
        engine.feed(apo_snapshot(
            apo_heartbeat(APO_BLOB_MINOR_V1_2, state),
            fresh,
            false,
        ));
        app.poll_audio();
    };
    let busy = |app: &App| app.calibration_measurement_availability().output_busy;
    says(&mut app, ApoAckState::Processing, true);
    assert!(!busy(&app));
    let can_begin = |app: &mut App| {
        assert!(app.open_output_calibration());
        app.poll_audio();
        let view = app.output_calibration_view().expect("open");
        app.cancel_output_calibration();
        view.notes.is_empty()
    };
    assert!(can_begin(&mut app));

    power(&mut app, false);
    assert!(busy(&app) && !can_begin(&mut app));
    power(&mut app, true);
    assert!(!busy(&app) && can_begin(&mut app));

    app.set_fxsound_process_running_for_tests(true);
    assert!(busy(&app) && !can_begin(&mut app));
    app.set_fxsound_process_running_for_tests(false);

    says(&mut app, ApoAckState::UnsupportedFormat, true);
    assert!(busy(&app) && !can_begin(&mut app));
    // Silent since: the status keeps to its last word, and the window lets a sound ask it anew.
    says(&mut app, ApoAckState::UnsupportedFormat, false);
    assert!(busy(&app) && can_begin(&mut app));
    app.audio_mode = None;
    assert!(!busy(&app), "another sound mode");
}

// ------------------------------------------------------------------- the additions of 1.3.0

/// The state's `field` comes to `value`.
fn served(addr: SocketAddr, key: &str, field: &str, value: &Value) {
    let body = state_until(addr, key, |body| body[field] == *value);
    assert_eq!(body[field], *value, "{field}");
}

#[test]
fn the_browser_panes_additions_reach_the_settings_the_pane_and_the_browser() {
    use crossfx_core::{PageAction, PageKey};
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    let (mut app, _engine, _dir, key) = serving();
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    let addr = app.browser_address().unwrap();
    let mut pane = app.settings_state();
    assert_eq!(state(addr, &key)["preserves_pitch"], false);

    app.handle_settings(&A::SetSpeedKeepPitch(true), &mut pane);
    assert!(app.settings.speed_keep_pitch && pane.settings.speed_keep_pitch);
    served(addr, &key, "preserves_pitch", &true.into());

    app.handle_settings(&A::SetSpeedWideRange(true), &mut pane);
    app.handle_settings(
        &A::SetSpeedRate {
            mode: SpeedMode::Speed,
            hundredths: 300,
        },
        &mut pane,
    );
    assert_eq!(pane.settings.speed_rate_speed, 3.0);
    assert!(app.state.speed_wide_range);
    // The tests' poll is an old script's.
    served(addr, &key, "rate", &2.0.into());
    app.handle_settings(&A::SetSpeedWideRange(false), &mut pane);
    assert_eq!(pane.settings.speed_rate_speed, 1.5);
    served(addr, &key, "rate", &1.5.into());

    for (mode, on) in [(SpeedMode::Original, true), (SpeedMode::Speed, true)] {
        app.handle_settings(&A::SetModeReverb { mode, on }, &mut pane);
        assert!(app.settings.mode_has_reverb(mode) && pane.settings.mode_has_reverb(mode));
        assert!(app.state.mode_has_reverb(mode));
    }
    let slowed = SpeedMode::Slowed;
    app.handle_settings(
        &A::SetModeReverb {
            mode: slowed,
            on: true,
        },
        &mut pane,
    );
    assert!(!app.settings.mode_has_reverb(slowed), "Slowed has none");
    served(addr, &key, "reverb_on", &true.into());

    let add = |site: &str, hundredths| A::AddSiteRule {
        site: site.to_owned(),
        mode: SpeedMode::Slowed,
        hundredths,
    };
    app.handle_settings(&add("https://www.youtube.com/watch", Some(70)), &mut pane);
    app.handle_settings(&add("youtube.com", None), &mut pane);
    app.handle_settings(&add("not a site", None), &mut pane);
    let rules = pane.settings.speed_site_rules.as_slice();
    assert_eq!(rules.len(), 1);
    assert_eq!(
        (rules[0].site.as_str(), rules[0].rate),
        ("youtube.com", Some(0.7))
    );
    served(addr, &key, "rules", &true.into());
    app.handle_settings(&A::SetSiteRuleRate(0, Some(80)), &mut pane);
    assert_eq!(pane.settings.speed_site_rules.as_slice()[0].rate, Some(0.8));
    app.handle_settings(&A::SetSiteRuleMode(0, SpeedMode::Original), &mut pane);
    app.handle_settings(&A::SetSiteRuleMode(5, SpeedMode::Original), &mut pane);
    let rule = &pane.settings.speed_site_rules.as_slice()[0];
    assert_eq!(
        (rule.speed_mode(), rule.rate),
        (Some(SpeedMode::Original), None)
    );

    app.handle_settings(&A::UseSuggestedPageKeys, &mut pane);
    app.handle_settings(&A::SetPageKey(PageAction::Loop, None), &mut pane);
    app.handle_settings(
        &A::SetPageKey(PageAction::Hold, PageKey::parse("Period")),
        &mut pane,
    );
    app.handle_settings(&A::SetPageHoldRate(300), &mut pane);
    app.handle_settings(&A::SetPageBadge(true), &mut pane);
    let tools = &pane.settings.page_tools;
    assert_eq!(tools.keys().count(), 4);
    assert_eq!(tools.hold_rate(), 3.0);
    assert!(tools.badge());
    assert_eq!(pane.settings.page_tools, app.settings.page_tools);

    app.handle_settings(&A::RemoveSiteRule(0), &mut pane);
    app.handle_settings(&A::ClearPageKeys, &mut pane);
    assert!(pane.settings.speed_site_rules.is_empty());
    assert_eq!(pane.settings.page_tools.keys().count(), 0);
    app.stop_the_browser_server();
}

#[test]
fn the_trays_quick_values_follow_the_wide_range_at_once() {
    use crossfx_ui::dialogs::settings::SettingsAction as A;
    let (mut app, _engine, _dir) = started();
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    let _ = app.take_tray_refresh();
    let mut pane = app.settings_state();
    for wide in [true, false] {
        // The rate stays as it was, so no event tells the tray.
        app.handle_settings(&A::SetSpeedWideRange(wide), &mut pane);
        assert_eq!(app.tray_speed().wide, wide);
        assert!(app.take_tray_refresh(), "{wide}");
    }
}

#[test]
fn with_the_power_off_or_the_modes_hidden_no_rule_tool_or_reverb_is_served() {
    let mut settings = Settings {
        speed_keep_pitch: true,
        speed_reverb_in_normal: true,
        ..Settings::default()
    };
    settings.page_tools.set_badge(true);
    let site = crossfx_core::site_rules::normalise_site("a.example").unwrap();
    settings
        .speed_site_rules
        .add(crossfx_core::SiteRule::new(
            &site,
            SpeedMode::SlowedReverb,
            None,
        ))
        .unwrap();
    let (mut app, _engine, _dir, _key) = serving_with(settings);
    let on = app.browser_snapshot();
    assert_eq!(on.mode, SpeedMode::Original);
    assert!(on.reverb_on && on.keep_pitch && on.page.is_some());
    assert_eq!(on.rules.len(), 1);
    app.handle(&[UiAction::TogglePower]);
    let off = |app: &App| Snapshot {
        crossfx_available: app.browser_snapshot().crossfx_available,
        ..Snapshot::normal()
    };
    assert_eq!(app.browser_snapshot(), off(&app));
    assert_eq!(
        app.reverb_state(),
        (ReverbState::Unavailable, Some(ReverbReason::PowerOff))
    );
    app.handle(&[UiAction::TogglePower]);
    assert_eq!(app.browser_snapshot(), on);
    app.set_speed_modes_off(true);
    assert_eq!(app.browser_snapshot(), off(&app));
    assert_eq!(app.reverb_state(), (ReverbState::Off, None));
    app.stop_the_browser_server();
}

#[test]
fn the_reverb_in_speed_reaches_the_speakers_when_the_page_cannot_play_it() {
    let (mut app, engine, _dir, key) = serving_with(Settings {
        speed_reverb_in_speed: true,
        ..Settings::default()
    });
    app.set_speed_mode(SpeedMode::Speed).unwrap();
    let (_, since) = app.browser_versions().unwrap();
    poll(&app, &key, "f1", since, 1);
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::DEFAULT_HALL);
    assert_eq!(app.reverb_state(), (ReverbState::On, None));
    // Slowed has none.
    app.set_speed_mode(SpeedMode::Slowed).unwrap();
    app.poll_audio();
    assert_eq!(hall(&engine), ModeReverb::Off);
    assert_eq!(app.reverb_state(), (ReverbState::Off, None));
    app.stop_the_browser_server();
}
