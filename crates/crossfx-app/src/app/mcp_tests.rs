//! Controller-level tests for the assistant (MCP) tools: governor invariants, preset and device
//! envelope checks, output-lane routing, persistence and the data whitelist.

use super::*;
use crate::mcp::governor::Param;
use crate::mcp::{McpErrorCode, McpOp, McpResult, McpSpeedMode};
use crossfx_core::{AppKey, Preset};
use serde_json::{Value, json};
fn preset_with_bass(name: &str, bass_db: f32) -> Preset {
    let mut preset = Preset {
        name: name.to_owned(),
        ..Preset::default()
    };
    preset.set_effect(Effect::Bass, (bass_db / 15.0).clamp(0.0, 1.0));
    preset.eq_bands = crossfx_core::eq::default_bands();
    preset
}

struct Fixture {
    app: App,
    engine: FakeEngine,
    dir: tempfile::TempDir,
}

fn fresh_fixture() -> Fixture {
    fixture()
}

fn fixture() -> Fixture {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let factory = dir.path().join("factory");
    let user = dir.path().join("user");
    std::fs::create_dir_all(&factory).expect("factory dir");
    for (name, bass) in [
        ("Quiet", 1.5),
        ("Medium", 6.0),
        ("Loud", 9.0),
        ("Flat", 0.0),
    ] {
        let preset = preset_with_bass(name, bass);
        crossfx_preset::save(&preset, &factory.join(format!("{name}.fac"))).expect("save preset");
    }
    let mut presets = PresetStore::with_dirs(vec![factory], user.clone());
    presets.rescan();
    let voices = InputPresetStore::with_dirs(Vec::new(), user.join("Input"));
    let settings = Settings {
        mcp_enabled: true,
        output_preset: "Quiet".to_owned(),
        ..Settings::default()
    };
    let engine = FakeEngine::new();
    let app = App::start_for_tests(settings, presets, voices, &engine);
    Fixture { app, engine, dir }
}

fn call(app: &mut App, op: McpOp) -> McpResult {
    app.mcp_call(op)
}

fn ok(app: &mut App, op: McpOp) -> Value {
    let result = call(app, op);
    assert!(result.ok, "tool call failed: {:?}", result.error);
    result.value.unwrap_or_else(|| json!({}))
}

const fn speed_mode(mode: McpSpeedMode, rate: Option<f64>) -> McpOp {
    McpOp::SetSpeedMode { mode, rate }
}

/// A browser script that has connected at some time, and answers as far as is known.
fn with_a_script(app: &mut App) {
    app.script_seen_for_tests(1);
}

fn error(app: &mut App, op: McpOp) -> crate::mcp::McpError {
    let result = call(app, op);
    assert!(
        !result.ok,
        "tool call unexpectedly succeeded: {:?}",
        result.value
    );
    result.error.expect("error body")
}

fn approx(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 0.01,
        "expected {expected}, got {actual}"
    );
}

fn device(name: &str, description: &str, default: bool) -> AudioDevice {
    AudioDevice {
        id: 7,
        name: name.to_owned(),
        description: description.to_owned(),
        is_default: default,
        direction: DeviceDirection::Output,
        form_factor: "speaker".to_owned(),
        is_virtual: false,
    }
}

fn input_device(name: &str, description: &str) -> AudioDevice {
    AudioDevice {
        id: 9,
        name: name.to_owned(),
        description: description.to_owned(),
        is_default: false,
        direction: DeviceDirection::Input,
        form_factor: "microphone".to_owned(),
        is_virtual: false,
    }
}

#[test]
fn the_switch_off_refuses_every_tool_and_says_where_to_enable_it() {
    let mut app = App::headless_for_tests();
    assert!(!app.settings.mcp_enabled, "off by default");
    for op in [
        McpOp::GetStatus,
        McpOp::ListPresets,
        McpOp::ListDevices,
        McpOp::ListApps,
        McpOp::SetPower { on: false },
        speed_mode(McpSpeedMode::Normal, None),
    ] {
        let err = error(&mut app, op);
        assert_eq!(err.code, McpErrorCode::Disabled);
        assert!(err.message.contains("Assistant (MCP)"), "{}", err.message);
    }
}

#[test]
fn invalid_operations_are_rejected_by_the_application_too() {
    let mut app = App::headless_for_tests();
    app.settings.mcp_enabled = true;
    for op in [
        McpOp::SetMasterGain { db: 20.5 },
        McpOp::SetBass { db: -1.0 },
        McpOp::SetEqBand {
            band: 0,
            gain_db: 13.0,
        },
        McpOp::SetEffects {
            clarity: None,
            ambience: None,
            surround: None,
            dynamic_boost: None,
        },
        McpOp::SelectPreset {
            preset: String::new(),
        },
    ] {
        assert_eq!(error(&mut app, op).code, McpErrorCode::Invalid);
    }
}

#[test]
fn status_presets_devices_and_apps_expose_only_the_whitelist_and_no_private_data() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.state.devices = vec![
        device("endpoint-secret-id-1", "Speakers", true),
        device("endpoint-secret-id-2", "Headphones", false),
        input_device("mic-secret-id", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    app.state.effects = [1.0, 2.0, 3.0, 4.0, 4.0];
    app.state.master_gain_db = -2.0;
    let app_key = AppKey {
        binary: "secret-binary-name".to_owned(),
        name: "Player".to_owned(),
        flatpak: "org.secret.Flatpak".to_owned(),
    };
    let input_key = AppKey {
        binary: "secret-input-binary".to_owned(),
        name: "Recorder".to_owned(),
        flatpak: String::new(),
    };
    app.receive(crossfx_core::messages::AudioToUi::AppStreams(vec![
        crossfx_core::messages::AppStream {
            id: 1,
            direction: DeviceDirection::Output,
            app: app_key,
            route: Some("Quiet".to_owned()),
        },
        crossfx_core::messages::AppStream {
            id: 2,
            direction: DeviceDirection::Input,
            app: input_key,
            route: None,
        },
    ]));

    let status = ok(app, McpOp::GetStatus);
    let object = status.as_object().expect("status object");
    for key in [
        "power",
        "preset",
        "preset_modified",
        "output_device",
        "output_devices",
        "master_gain_db",
        "effects",
        "eq_on",
        "eq_bands",
        "limits",
        "sound_mode",
        "speed_mode",
        "version",
    ] {
        assert!(object.contains_key(key), "missing {key}");
    }
    for forbidden in ["microphone", "input", "node_name", "id", "path"] {
        assert!(!object.contains_key(forbidden), "leaked key {forbidden}");
    }
    assert_eq!(status["output_device"], "Speakers");
    assert_eq!(status["output_devices"], json!(["Speakers", "Headphones"]));
    assert_eq!(status["effects"]["clarity"], 1.0);
    assert_eq!(status["effects"]["dynamic_boost"], 4.0);
    assert_eq!(status["effects"]["bass_db"], 6.0);
    assert_eq!(status["limits"]["master_gain_db"]["step"], 3.0);
    let status_text = status.to_string();
    for secret in [
        "endpoint-secret-id-1",
        "endpoint-secret-id-2",
        "mic-secret-id",
        "USB Mic",
    ] {
        assert!(
            !status_text.contains(secret),
            "status leaked {secret}: {status_text}"
        );
    }

    let devices = ok(app, McpOp::ListDevices);
    assert_eq!(
        devices["devices"],
        json!([
            {"name": "Speakers", "description": "Speakers", "default": true, "selected": true, "present": true},
            {"name": "Headphones", "description": "Headphones", "default": false, "selected": false, "present": true},
        ])
    );
    let devices_text = devices.to_string();
    assert!(
        !devices_text.contains("endpoint-secret-id"),
        "{devices_text}"
    );

    let presets = ok(app, McpOp::ListPresets);
    let list = presets["presets"].as_array().expect("preset list");
    assert_eq!(list.len(), 4, "{presets}");
    let quiet = list
        .iter()
        .find(|entry| entry["name"] == "Quiet")
        .expect("Quiet listed");
    assert_eq!(
        quiet,
        &json!({"name": "Quiet", "built_in": true, "selected": true, "modified": false})
    );

    let apps = ok(app, McpOp::ListApps);
    let listed = apps["apps"].as_array().expect("apps");
    assert_eq!(listed.len(), 1, "only the output-playing app: {apps}");
    let entry = listed[0].as_object().expect("app object");
    let mut keys: Vec<&str> = entry.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["name", "preset", "routed_preset"]);
    assert_eq!(apps["apps"][0]["name"], "Player");
    assert_eq!(apps["apps"][0]["routed_preset"], "Quiet");
    let apps_text = apps.to_string();
    assert!(!apps_text.contains("secret-binary-name"));
    assert!(!apps_text.contains("org.secret.Flatpak"));
    assert!(!apps_text.contains("Recorder"));
    assert!(!apps_text.contains("secret-input-binary"));
}

#[test]
fn master_gain_steps_ceiling_user_edits_and_limits_follow_the_governor() {
    let mut app = App::headless_for_tests();
    app.settings.mcp_enabled = true;
    // The user set +6 dB before the assistant's first call.
    app.handle(&[UiAction::SetMasterGain(6.0)]);

    // A decrease from +6 to -20 is one unrestricted call.
    let down = ok(&mut app, McpOp::SetMasterGain { db: -20.0 });
    assert_eq!(down["applied"], -20.0);
    assert_eq!(down["limited"], false);
    assert_eq!(down["limited_by"], json!([]));

    // From -20 a +10 request moves only one step (to -17) and says why.
    let up = ok(&mut app, McpOp::SetMasterGain { db: 10.0 });
    assert_eq!(up["applied"], -17.0);
    assert_eq!(up["limited"], true);
    assert_eq!(up["limited_by"], json!(["step"]));
    assert_eq!(up["limits"]["master_gain_db"]["ceiling"], 6.0);
    assert_eq!(up["limits"]["master_gain_db"]["max_next_raise"], 3.0);

    // Two more calls climb by one step each until the user's +6 ceiling.
    assert_eq!(
        ok(&mut app, McpOp::SetMasterGain { db: 10.0 })["applied"],
        -14.0
    );
    assert_eq!(
        ok(&mut app, McpOp::SetMasterGain { db: 10.0 })["applied"],
        -11.0
    );
    let mut value = -11.0;
    while value < 6.0 {
        let result = ok(&mut app, McpOp::SetMasterGain { db: 20.0 });
        let applied = result["applied"].as_f64().unwrap();
        assert!(applied <= 6.0);
        assert!(applied - value <= 3.0 + 1e-9);
        value = applied;
    }
    assert_eq!(value, 6.0);
    let at_ceiling = ok(&mut app, McpOp::SetMasterGain { db: 8.0 });
    assert_eq!(at_ceiling["applied"], 6.0);
    assert_eq!(at_ceiling["limited"], true);
    assert!(
        at_ceiling["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );

    // The user lowers the slider to 2 in CrossFX (any non-assistant path): that becomes the
    // ceiling at the next call.
    app.handle(&[UiAction::SetMasterGain(2.0)]);
    let status = ok(&mut app, McpOp::GetStatus);
    assert_eq!(status["master_gain_db"], 2.0);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], 2.0);
    let cap = ok(&mut app, McpOp::SetMasterGain { db: 5.0 });
    assert_eq!(cap["applied"], 2.0);
    assert_eq!(cap["limited"], true);
    assert_eq!(cap["limited_by"], json!(["ceiling"]));

    // The user raises it to 10: the ceiling follows the user's new level.
    app.handle(&[UiAction::SetMasterGain(10.0)]);
    let status = ok(&mut app, McpOp::GetStatus);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], 10.0);
    // The assistant lowers to 0 freely, then may climb by steps up to the ceiling 10.
    let down = ok(&mut app, McpOp::SetMasterGain { db: 0.0 });
    assert_eq!(down["applied"], 0.0);
    let first = ok(&mut app, McpOp::SetMasterGain { db: 20.0 });
    assert_eq!(first["applied"], 3.0);
    let second = ok(&mut app, McpOp::SetMasterGain { db: 20.0 });
    assert_eq!(second["applied"], 6.0);
    let third = ok(&mut app, McpOp::SetMasterGain { db: 20.0 });
    assert_eq!(third["applied"], 9.0);
    let fourth = ok(&mut app, McpOp::SetMasterGain { db: 20.0 });
    assert_eq!(fourth["applied"], 10.0);
    assert_eq!(fourth["limited"], true);
    assert!(
        fourth["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );
}

#[test]
fn bass_effects_and_eq_bands_each_have_their_own_step_and_ceiling() {
    let mut app = App::headless_for_tests();
    app.settings.mcp_enabled = true;
    // The user moves the governed controls: bass slider 4 = +6 dB, clarity 4, ambience 2,
    // surround 1, dynamic boost 3; EQ band 0 at +6 dB.
    app.handle(&[
        UiAction::SetEffect(Effect::Bass, 4.0),
        UiAction::SetEffect(Effect::Fidelity, 4.0),
        UiAction::SetEffect(Effect::Ambience, 2.0),
        UiAction::SetEffect(Effect::Surround, 1.0),
        UiAction::SetEffect(Effect::DynamicBoost, 3.0),
        UiAction::SetBandGain(0, 6.0),
    ]);

    // Bass: lowering is free, raising is capped at +3 dB per call and the user's +6 ceiling.
    let down = ok(&mut app, McpOp::SetBass { db: 0.0 });
    assert_eq!(down["applied"], 0.0);
    assert_eq!(down["limited"], false);
    let up = ok(&mut app, McpOp::SetBass { db: 15.0 });
    assert_eq!(up["applied"], 3.0);
    assert_eq!(up["limited"], true);
    assert_eq!(up["limited_by"], json!(["step"]));
    let capped = ok(&mut app, McpOp::SetBass { db: 15.0 });
    assert_eq!(capped["applied"], 6.0);
    assert_eq!(capped["limited"], true);
    assert!(
        capped["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );
    assert_eq!(capped["limits"]["bass_db"]["ceiling"], 6.0);

    // Effects: one call with several fields limits each field separately.
    let mixed = ok(
        &mut app,
        McpOp::SetEffects {
            clarity: Some(10.0),      // +6 asked: ceiling 4, step would allow 6 -> 4
            ambience: Some(0.0),      // decrease: free
            surround: Some(5.0),      // +4 asked: ceiling 1 -> 1
            dynamic_boost: Some(4.0), // +1 asked: within step but ceiling 3 -> 3
        },
    );
    assert_eq!(mixed["limited"], true);
    assert_eq!(
        mixed["requested"],
        json!({"clarity": 10.0, "ambience": 0.0, "surround": 5.0, "dynamic_boost": 4.0})
    );
    assert_eq!(
        mixed["applied"],
        json!({"clarity": 4.0, "ambience": 0.0, "surround": 1.0, "dynamic_boost": 3.0})
    );
    assert_eq!(mixed["limited_by"]["ambience"], json!([]));
    assert_eq!(mixed["limited_by"]["clarity"], json!(["step", "ceiling"]));
    assert_eq!(mixed["limited_by"]["surround"], json!(["step", "ceiling"]));
    assert_eq!(mixed["limited_by"]["dynamic_boost"], json!(["ceiling"]));
    assert_eq!(
        mixed["effects"],
        json!({"clarity": 4.0, "ambience": 0.0, "surround": 1.0, "dynamic_boost": 3.0, "bass_db": 6.0})
    );
    // The ceilings did not rise from the assistant's call.
    let status = ok(&mut app, McpOp::GetStatus);
    assert_eq!(status["limits"]["effects"]["clarity"]["ceiling"], 4.0);
    assert_eq!(status["limits"]["effects"]["ambience"]["ceiling"], 2.0);
    assert_eq!(status["limits"]["effects"]["surround"]["ceiling"], 1.0);
    assert_eq!(status["limits"]["effects"]["dynamic_boost"]["ceiling"], 3.0);

    // Equalizer: band 0 at +6, band 1 at 0; index and step/ceiling checked.
    let eq = ok(
        &mut app,
        McpOp::SetEqBand {
            band: 0,
            gain_db: 12.0,
        },
    );
    assert_eq!(eq["applied"], 6.0);
    assert_eq!(eq["limited"], true);
    assert_eq!(eq["band"], 0);
    let eq_down = ok(
        &mut app,
        McpOp::SetEqBand {
            band: 0,
            gain_db: -12.0,
        },
    );
    assert_eq!(eq_down["applied"], -12.0);
    assert_eq!(eq_down["limited"], false);
    let eq_band1 = ok(
        &mut app,
        McpOp::SetEqBand {
            band: 1,
            gain_db: 5.0,
        },
    );
    assert_eq!(eq_band1["applied"], 0.0);
    assert_eq!(eq_band1["limited_by"], json!(["step", "ceiling"]));
    let out_of_range = error(
        &mut app,
        McpOp::SetEqBand {
            band: 10,
            gain_db: 1.0,
        },
    );
    assert_eq!(out_of_range.code, McpErrorCode::Invalid);
    assert!(
        out_of_range.message.contains("0 to 9"),
        "{}",
        out_of_range.message
    );

    // A 31-band ladder makes band 30 valid and band 31 invalid; the band ceilings reset with
    // the ladder the user chose.
    app.handle(&[UiAction::SetBandCount(31)]);
    let status = ok(&mut app, McpOp::GetStatus);
    assert_eq!(status["eq_bands"].as_array().unwrap().len(), 31);
    let band30 = ok(
        &mut app,
        McpOp::SetEqBand {
            band: 30,
            gain_db: 1.0,
        },
    );
    assert_eq!(band30["applied"], 0.0);
    assert_eq!(band30["band"], 30);
    let bad = error(
        &mut app,
        McpOp::SetEqBand {
            band: 31,
            gain_db: 1.0,
        },
    );
    assert_eq!(bad.code, McpErrorCode::Invalid);
}

#[test]
fn select_preset_refuses_modified_current_and_envelope_violations_without_changing_anything() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let initial = ok(app, McpOp::GetStatus);
    let initial_bass = initial["effects"]["bass_db"].as_f64().unwrap();
    assert_eq!(initial["preset"], "Quiet");
    assert_eq!(initial["preset_modified"], false);
    assert!(initial_bass > 1.0 && initial_bass < 2.0, "{initial_bass}");
    let quiet_lower = app
        .state
        .presets
        .iter()
        .position(|p| p.name == "Quiet")
        .unwrap();
    let _ = quiet_lower;
    let engine_sent_before = fixture.engine.take_sent();

    // Medium is +6 dB against Quiet's ~+1.5 dB with ceiling ~+1.5: refused whole.
    let refused = error(
        app,
        McpOp::SelectPreset {
            preset: "Medium".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused);
    assert!(refused.message.contains("Medium"), "{}", refused.message);
    assert!(
        refused.message.contains("CrossFX yourself"),
        "{}",
        refused.message
    );
    let after_refusal = ok(app, McpOp::GetStatus);
    assert_eq!(after_refusal["preset"], "Quiet");
    assert_eq!(after_refusal["effects"], initial["effects"]);
    assert_eq!(after_refusal["preset_modified"], false);
    assert!(
        fixture.engine.take_sent().is_empty(),
        "a refused preset changed nothing in the engine"
    );

    // A preset that only lowers the governed values is applied normally.
    let selected = ok(
        app,
        McpOp::SelectPreset {
            preset: "Flat".to_owned(),
        },
    );
    assert_eq!(selected["preset"], "Flat");
    assert_eq!(selected["preset_modified"], false);
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["preset"], "Flat");
    assert_eq!(status["effects"]["bass_db"], 0.0);
    assert_eq!(status["preset_modified"], false);
    let _ = engine_sent_before;

    // Unknown preset: not found.
    let missing = error(
        app,
        McpOp::SelectPreset {
            preset: "No Such".to_owned(),
        },
    );
    assert_eq!(missing.code, McpErrorCode::NotFound);

    // The assistant's own change marks the preset modified; selecting another preset then
    // refuses rather than stashing or losing the edits.
    let _ = ok(app, McpOp::SetBass { db: 1.0 });
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["preset_modified"], true);
    let refused = error(
        app,
        McpOp::SelectPreset {
            preset: "Quiet".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused);
    assert!(
        refused.message.contains("unsaved changes"),
        "{}",
        refused.message
    );
    let still = ok(app, McpOp::GetStatus);
    assert_eq!(still["preset"], "Flat");
    assert_eq!(still["effects"]["bass_db"], 1.0);
    assert_eq!(still["preset_modified"], true);
}

#[test]
fn a_preset_is_checked_against_the_equalizer_that_is_heard() {
    let mut fixture = fresh_fixture();
    let factory = fixture.dir.path().join("factory");
    for (name, eq_on, boost) in [
        ("Hidden boost", false, 12.0),
        ("Heard boost", true, 12.0),
        ("Heard step", true, 3.0),
        ("Heard cut", true, -12.0),
        ("Off", false, 0.0),
    ] {
        let mut preset = preset_with_bass(name, 0.0);
        preset.eq_on = eq_on;
        for band in &mut preset.eq_bands {
            band.boost_db = boost;
        }
        crossfx_preset::save(&preset, &factory.join(format!("{name}.fac"))).expect("save preset");
    }
    let app = &mut fixture.app;
    app.presets.rescan();
    app.refresh_preset_list();
    let pick = |app: &mut App, name: &str| {
        let at = app
            .state
            .presets
            .iter()
            .position(|preset| preset.name == name)
            .expect("listed");
        app.handle(&[UiAction::SelectPreset(at)]);
    };
    let select = |name: &str| McpOp::SelectPreset {
        preset: name.to_owned(),
    };
    // The equalizer is off and its gains are +12 dB: nobody hears them, so a preset that plays
    // the same gains is a raise of 12 dB, by either way of selecting it.
    pick(app, "Hidden boost");
    assert_eq!(ok(app, McpOp::GetStatus)["eq_bands"][0]["gain_db"], 12.0);
    let refused = error(app, select("Heard boost"));
    assert_eq!(refused.code, McpErrorCode::Refused);
    app.state.devices = vec![
        device("cap.speakers", "Speakers", true),
        device("cap.headphones", "Headphones", false),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    app.settings.remember_device_preset(
        "cap.headphones",
        "Headphones",
        "Heard boost",
        "headphone",
        DeviceDirection::Output,
    );
    let refused = error(
        app,
        McpOp::SelectOutputDevice {
            device: "Headphones".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused);
    // What the tools report stays the gains as set.
    assert_eq!(ok(app, McpOp::GetStatus)["eq_bands"][0]["gain_db"], 12.0);
    assert_eq!(ok(app, select("Heard step"))["preset"], "Heard step");
    // Taking heard cuts away is a raise too; hiding a boost is not.
    pick(app, "Heard cut");
    assert_eq!(error(app, select("Off")).code, McpErrorCode::Refused);
    pick(app, "Heard boost");
    assert_eq!(ok(app, select("Hidden boost"))["preset"], "Hidden boost");
}

#[test]
fn select_output_device_checks_readiness_envelope_and_matches_only_outputs() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.state.devices = vec![
        device("cap.speakers", "Speakers", true),
        device("cap.headphones", "Headphones", false),
        device("cap.flatphones", "Flatphones", false),
        input_device("cap.mic", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = false;
    app.settings.remember_device_preset(
        "cap.headphones",
        "Headphones",
        "Loud",
        "headphone",
        DeviceDirection::Output,
    );
    app.settings.remember_device_preset(
        "cap.flatphones",
        "Flatphones",
        "Flat",
        "headphone",
        DeviceDirection::Output,
    );

    // Before the device list has ever arrived: retry, not a choice.
    let not_ready = error(
        app,
        McpOp::SelectOutputDevice {
            device: "Headphones".to_owned(),
        },
    );
    assert_eq!(not_ready.code, McpErrorCode::Refused);
    assert!(
        not_ready.message.contains("not ready"),
        "{}",
        not_ready.message
    );
    app.devices_seen = true;
    let _ = fixture.engine.take_sent();

    // "off" is refused; a microphone or unknown name is not found.
    assert_eq!(
        error(
            app,
            McpOp::SelectOutputDevice {
                device: "off".to_owned()
            }
        )
        .code,
        McpErrorCode::Refused
    );
    assert_eq!(
        error(
            app,
            McpOp::SelectOutputDevice {
                device: "USB Mic".to_owned()
            }
        )
        .code,
        McpErrorCode::NotFound
    );
    assert_eq!(
        error(
            app,
            McpOp::SelectOutputDevice {
                device: "Nowhere".to_owned()
            }
        )
        .code,
        McpErrorCode::NotFound
    );

    // Headphones remembers Loud, which violates the envelope: refused whole, no device move.
    let refused = error(
        app,
        McpOp::SelectOutputDevice {
            device: "Headphones".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused);
    assert!(
        refused.message.contains("Headphones"),
        "{}",
        refused.message
    );
    assert_eq!(app.state.selected_output, Some(0));
    assert!(
        !fixture
            .engine
            .take_sent()
            .iter()
            .any(|message| matches!(message, UiToAudio::SelectDevice { .. })),
        "a refused device selection sends nothing to the engine"
    );

    // Flatphones remembers Flat (only lowers bass): selected, its preset applied.
    let chosen = ok(
        app,
        McpOp::SelectOutputDevice {
            device: "Flatphones".to_owned(),
        },
    );
    assert_eq!(chosen["device"], "Flatphones");
    assert_eq!(chosen["preset"], "Flat");
    assert_eq!(app.state.selected_output, Some(2));
    assert_eq!(app.settings.output_device_name, "cap.flatphones");
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["preset"], "Flat");
    assert_eq!(status["effects"]["bass_db"], 0.0);
    assert!(
        fixture.engine.take_sent().iter().any(|message| matches!(
            message,
            UiToAudio::SelectDevice { direction: DeviceDirection::Output, node_name }
                if node_name == "cap.flatphones"
        )),
        "the engine was told to move the output lane"
    );
    let devices = ok(app, McpOp::ListDevices);
    assert_eq!(
        devices["devices"][2],
        json!({"name": "Flatphones", "description": "Flatphones", "default": false, "selected": true, "present": true})
    );
    let devices_text = devices.to_string();
    assert!(!devices_text.contains("cap."), "{devices_text}");
}

#[test]
fn power_toggles_through_the_normal_path_with_events_and_saved_settings() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let settings_path = fixture.dir.path().join("settings.toml");
    app.settings_file = Some(settings_path.clone());
    app.drain_events();
    let result = ok(app, McpOp::SetPower { on: false });
    assert_eq!(result["power"], false);
    assert!(!app.state.power);
    assert!(!app.settings.power);
    let events = app.drain_events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AppEvent::Power { on: false })),
        "{events:?}"
    );
    let saved = std::fs::read_to_string(&settings_path).expect("settings written");
    assert!(saved.contains("power = false"), "{saved}");
    assert!(saved.contains("mcp_enabled = true"), "{saved}");
    let status = crate::commands::status_document(app);
    assert!(!status.power);
    // Setting the already-current state changes nothing and still reports the state.
    let same = ok(app, McpOp::SetPower { on: false });
    assert_eq!(same["power"], false);
}

#[test]
fn assistant_changes_reach_the_fake_engine_watch_events_and_status() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.drain_events();
    let _ = ok(app, McpOp::SetBass { db: 1.0 });
    let events = app.drain_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            AppEvent::PresetChanged {
                direction: DeviceDirection::Output,
                modified: true,
                ..
            }
        )),
        "{events:?}"
    );
    let params = fixture.engine.params().expect("output snapshot published");
    let played = app.played_params();
    assert!((params.effect(Effect::Bass) - played.effect(Effect::Bass)).abs() < 1e-6);
    approx(f64::from(params.effect(Effect::Bass)), 1.0 / 15.0);
    let status = crate::commands::status_document(app);
    assert_eq!(status.power, app.state.power);
    assert_eq!(status.selected_preset.as_deref(), Some("Quiet"));
    assert!(
        status
            .output_presets
            .built_in
            .iter()
            .chain(&status.output_presets.user_defined)
            .any(|p| p.name == "Quiet" && p.modified)
    );
    let mcp_status = ok(app, McpOp::GetStatus);
    assert_eq!(mcp_status["preset_modified"], true);
    approx(mcp_status["effects"]["bass_db"].as_f64().unwrap(), 1.0);
}

#[test]
fn editing_the_microphone_lane_leaves_the_input_controls_alone_and_changes_the_output() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    // The user raises Bass to slider 4 (+6 dB): the assistant's ceiling for bass.
    app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
    // Turn the input lane on and put the window on it.
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
    assert_eq!(app.state.direction, DeviceDirection::Input);
    let input_makeup_before = app.input_params().makeup_db;
    let input_bands_before = {
        let (centres, boosts) = app.input_params().bands();
        (centres.to_vec(), boosts.to_vec())
    };

    let _ = ok(app, McpOp::SetMasterGain { db: -5.0 });
    let _ = ok(app, McpOp::SetBass { db: 3.0 });
    let _ = ok(
        app,
        McpOp::SetEffects {
            clarity: Some(0.0),
            ambience: Some(0.0),
            surround: Some(0.0),
            dynamic_boost: Some(0.0),
        },
    );
    let _ = ok(
        app,
        McpOp::SetEqBand {
            band: 0,
            gain_db: -2.0,
        },
    );

    assert_eq!(
        app.state.direction,
        DeviceDirection::Input,
        "the window stays on the microphone"
    );
    assert_eq!(app.input_params().makeup_db, input_makeup_before);
    {
        let (centres, boosts) = app.input_params().bands();
        assert_eq!(
            (centres, boosts),
            (
                input_bands_before.0.as_slice(),
                input_bands_before.1.as_slice()
            )
        );
    }
    assert!(
        !app.state
            .presets
            .iter()
            .any(|p| p.modified && p.name == "Quiet")
    );

    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["master_gain_db"], -5.0);
    assert_eq!(status["preset"], "Quiet");
    assert_eq!(status["effects"]["bass_db"], 3.0);
    assert_eq!(status["eq_bands"][0]["gain_db"], -2.0);
    assert_eq!(app.settings.master_gain, -5.0);
    let played = app.played_params();
    assert!((f64::from(played.effect(Effect::Bass)) * 15.0 - 3.0).abs() < 0.01);

    // Back on the speakers, the edits are there and the preset is marked modified.
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
    assert_eq!(app.state.master_gain_db, -5.0);
    approx(
        f64::from(app.state.effects[Effect::Bass as usize]) * 1.5,
        3.0,
    );
}

#[test]
fn settings_save_and_a_restarted_instance_starts_with_the_saved_level_as_ceiling() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let settings_path = fixture.dir.path().join("settings.toml");
    app.settings_file = Some(settings_path.clone());
    let _ = ok(app, McpOp::SetMasterGain { db: -4.0 });
    let saved_text = std::fs::read_to_string(&settings_path).expect("saved settings");
    assert!(saved_text.contains("master_gain = -4"), "{saved_text}");
    let saved = Settings::load_from(&settings_path);
    assert_eq!(saved.master_gain, -4.0);
    assert!(saved.mcp_enabled);
    assert_eq!(saved.output_preset, "Quiet");

    // A new instance starts from the saved values: its ceiling is the current level (including
    // the assistant's decrease), not any remembered old ceiling.
    let factory = fixture.dir.path().join("factory");
    let user = fixture.dir.path().join("user");
    let mut presets = PresetStore::with_dirs(vec![factory], user.clone());
    presets.rescan();
    let voices = InputPresetStore::with_dirs(Vec::new(), user.join("Input"));
    let engine = FakeEngine::new();
    let mut restarted = App::start_for_tests(saved, presets, voices, &engine);
    let status = ok(&mut restarted, McpOp::GetStatus);
    assert_eq!(status["master_gain_db"], -4.0);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], -4.0);
    let raise = ok(&mut restarted, McpOp::SetMasterGain { db: 0.0 });
    assert_eq!(
        raise["applied"], -4.0,
        "the saved level is the user's ceiling"
    );
    assert_eq!(raise["limited"], true);
}

#[test]
fn preset_and_bass_edits_are_stashed_as_modified_and_the_default_snippet_is_valid_json() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let _ = ok(app, McpOp::SetBass { db: 0.0 });
    let snapshot = app
        .lane_snapshot(DeviceDirection::Output)
        .expect("preset snapshot");
    let (preset, modified) = snapshot;
    assert!(modified, "the assistant's edit marks the preset modified");
    assert_eq!(preset.name(), "Quiet");
    let stash = app.autosave_lane_preset(&preset);
    assert!(stash, "the modified preset can be autosaved like any edit");
    drop(fixture);

    let path = std::path::Path::new(r"C:\Program Files\CrossFX\crossfx.exe");
    let snippet = App::mcp_config_snippet_for_exe(path);
    let parsed: Value = serde_json::from_str(&snippet).expect("valid JSON snippet");
    assert_eq!(
        parsed["mcpServers"]["crossfx"]["command"],
        r"C:\Program Files\CrossFX\crossfx.exe"
    );
    assert_eq!(parsed["mcpServers"]["crossfx"]["args"], json!(["--mcp"]));
    assert!(
        snippet.contains(r"\\"),
        "backslashes are JSON-escaped: {snippet}"
    );
}

#[test]
fn the_settings_actions_toggle_the_switch_and_copy_the_snippet() {
    use crossfx_ui::dialogs::settings::SettingsAction;
    let mut app = App::headless_for_tests();
    let mut pane = app.settings_state();
    assert!(!pane.settings.mcp_enabled);
    assert!(!pane.mcp_snippet.is_empty());
    let parsed: Value = serde_json::from_str(&pane.mcp_snippet).expect("valid snippet");
    assert_eq!(parsed["mcpServers"]["crossfx"]["args"], json!(["--mcp"]));

    app.handle_settings(&SettingsAction::SetMcpEnabled(true), &mut pane);
    assert!(app.settings.mcp_enabled);
    assert!(pane.settings.mcp_enabled);
    // The switch takes effect for calls at once.
    assert!(app.mcp_call(McpOp::GetStatus).ok);

    app.handle_settings(&SettingsAction::CopyMcpConfig, &mut pane);
    assert_eq!(
        pane.mcp_clipboard.as_deref(),
        Some(pane.mcp_snippet.as_str())
    );
    assert!(pane.mcp_copied_at.is_some());
    assert!(
        pane.mcp_copied_remaining(std::time::Instant::now())
            .is_some()
    );

    // Switching the consent off takes effect at once for the next call.
    app.handle_settings(&SettingsAction::SetMcpEnabled(false), &mut pane);
    assert!(!app.settings.mcp_enabled);
    assert!(!pane.settings.mcp_enabled);
    assert_eq!(
        error(&mut app, McpOp::GetStatus).code,
        McpErrorCode::Disabled
    );
}

struct DeliveredMessages(crossbeam_channel::Sender<Message>);

impl crate::notify::Sink for DeliveredMessages {
    fn deliver(&mut self, message: &Message, _replaces: Option<u32>) -> Option<u32> {
        let _ = self.0.send(message.clone());
        Some(1)
    }
}

#[test]
fn set_power_sends_the_power_notification_like_the_command_line_path() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let (tx, rx) = crossbeam_channel::unbounded();
    app.notifier = Notifier::with_sink(false, DeliveredMessages(tx));
    let _ = ok(app, McpOp::SetPower { on: false });
    let message = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("power notification");
    assert_eq!(message.body, "CrossFX is off.");
    let _ = ok(app, McpOp::SetPower { on: true });
    let message = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("power notification");
    assert_eq!(message.body, "CrossFX is on.");
}

#[test]
fn a_user_preset_choice_updates_the_bass_ceiling() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let initial = ok(app, McpOp::GetStatus);
    let initial_bass = initial["effects"]["bass_db"].as_f64().unwrap();
    let medium = app
        .state
        .presets
        .iter()
        .position(|preset| preset.name == "Medium")
        .expect("Medium listed");
    app.handle(&[UiAction::SelectPreset(medium)]);
    let status = ok(app, McpOp::GetStatus);
    let medium_bass = status["effects"]["bass_db"].as_f64().unwrap();
    assert!(
        medium_bass > initial_bass + 2.0,
        "{initial_bass} -> {medium_bass}"
    );
    approx(
        status["limits"]["bass_db"]["ceiling"].as_f64().unwrap(),
        medium_bass,
    );
    let down = ok(app, McpOp::SetBass { db: 0.0 });
    assert_eq!(down["limited"], false);
    let up = ok(app, McpOp::SetBass { db: 10.0 });
    assert_eq!(up["applied"], 3.0);
    assert_eq!(up["limited_by"], json!(["step"]));
}

#[test]
fn the_governor_ceiling_never_grows_from_assistant_calls_across_a_random_walk() {
    // A pure-governor walk over user edits and assistant calls, complementing the unit
    // property test with the Param values the application reads.
    let mut state = crate::mcp::governor::McpGovernor::default();
    let mut values = crate::mcp::governor::ParamValues {
        master_gain_db: -3.0,
        bass_db: 4.0,
        effects: [1.0, 2.0, 3.0, 4.0],
        eq: vec![0.0; 10],
    };
    state.sync(&values);
    let params = [
        Param::Master,
        Param::Bass,
        Param::Effect(0),
        Param::Effect(1),
        Param::Effect(2),
        Param::Effect(3),
        Param::Eq(0),
    ];
    let mut seed = 0x1234_u64;
    for _ in 0..200 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let pick = ((seed >> 33) as usize) % params.len();
        let param = params[pick];
        let cur = values.get(param).unwrap();
        let ceiling_before = state.ceiling(param).unwrap();
        if (seed >> 40).is_multiple_of(5) {
            // User edit in the legal range (moving down or up).
            let value = cur - 1.0;
            values.set(param, value);
            state.sync(&values);
            assert_eq!(state.ceiling(param), Some(value));
        } else {
            let target = cur + 4.5;
            let decision = state.decide(&values, param, target);
            let allowed = ceiling_before.min(cur + param.step());
            assert!(decision.applied <= allowed + 1e-9);
            values.set(param, decision.applied);
            state.record_known(param, decision.applied);
            assert_eq!(state.ceiling(param), Some(ceiling_before));
        }
    }
}

// ---- audit regression tests ---------------------------------------------------------------

#[test]
fn output_ladder_prechecks_use_the_parked_output_controls_while_the_window_edits_input() {
    for count in [10_usize, 5] {
        let mut fixture = fresh_fixture();
        let app = &mut fixture.app;
        if app.state.eq_bands.len() != count {
            app.handle(&[UiAction::SetBandCount(count)]);
        }
        let custom: Vec<f32> = (0..count)
            .map(|index| 1300.0 + index as f32 * 137.0)
            .collect();
        for (band, hz) in app.state.eq_bands.iter_mut().zip(&custom) {
            band.center_hz = *hz;
        }
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        assert_eq!(app.state.direction, DeviceDirection::Input);
        let input_centers: Vec<f32> = app.state.eq_bands.iter().map(|b| b.center_hz).collect();
        assert_ne!(input_centers, custom, "the two lanes differ");
        assert_eq!(app.output_music_ladder(), custom);

        // Selecting a preset from the microphone lane's window works on the output ladder.
        let selected = ok(
            app,
            McpOp::SelectPreset {
                preset: "Flat".to_owned(),
            },
        );
        assert_eq!(selected["preset"], "Flat");
        assert_eq!(app.state.direction, DeviceDirection::Input);

        // And selecting a device checks the remembered preset on that same ladder.
        app.state.devices = vec![
            device("cap.speakers", "Speakers", true),
            device("cap.flatphones", "Flatphones", false),
            input_device("cap.mic", "USB Mic"),
        ];
        app.state.selected_output = Some(0);
        app.devices_seen = true;
        app.settings.remember_device_preset(
            "cap.flatphones",
            "Flatphones",
            "Flat",
            "headphone",
            DeviceDirection::Output,
        );
        let chosen = ok(
            app,
            McpOp::SelectOutputDevice {
                device: "Flatphones".to_owned(),
            },
        );
        assert_eq!(chosen["preset"], "Flat");
        assert_eq!(app.state.direction, DeviceDirection::Input);
        assert_eq!(app.state.selected_output, Some(1));
    }
}

#[test]
fn output_ladder_prechecks_fit_nonzero_presets_on_the_parked_output_ladder() {
    let mut fixture = fresh_fixture();
    let factory = fixture.dir.path().join("factory");
    let custom: Vec<f32> = (0..5).map(|index| 1300.0 + index as f32 * 137.0).collect();
    let base = Preset {
        name: "Base".to_owned(),
        eq_bands: custom
            .iter()
            .enumerate()
            .map(|(index, &hz)| crossfx_core::EqBand::new(hz, if index >= 2 { 9.0 } else { 0.0 }))
            .collect(),
        ..Preset::default()
    };
    crossfx_preset::save(&base, &factory.join("Base.fac")).expect("save Base");
    let mut boost = Preset {
        name: "Boost".to_owned(),
        ..Preset::default()
    };
    boost.eq_bands = crossfx_core::eq::default_bands();
    boost.eq_bands[5].boost_db = 9.0; // 1360.79 Hz on the ten-band ladder.
    crossfx_preset::save(&boost, &factory.join("Boost.fac")).expect("save Boost");

    let app = &mut fixture.app;
    app.presets.rescan();
    app.refresh_preset_list();
    app.handle(&[UiAction::SetBandCount(5)]);
    for (band, hz) in app.state.eq_bands.iter_mut().zip(&custom) {
        band.center_hz = *hz;
    }
    let base_index = app
        .state
        .presets
        .iter()
        .position(|preset| preset.name == "Base")
        .expect("Base listed");
    app.handle(&[UiAction::SelectPreset(base_index)]);
    assert_eq!(
        app.state
            .eq_bands
            .iter()
            .map(|band| band.boost_db)
            .collect::<Vec<_>>(),
        vec![0.0, 0.0, 9.0, 9.0, 9.0]
    );
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert_eq!(app.output_music_ladder(), custom);

    // Fitted on the parked output ladder (1300-1848 Hz), Boost's 1360.79 Hz band lands on bands
    // 0 and 1, whose ceiling is 0: refused whole. Fitted on the microphone window's default
    // 62.5-16000 Hz ladder it would land on bands 2 and 3, which are already at 9 dB, and a
    // wrong-ladder precheck would let it through.
    let refused = error(
        app,
        McpOp::SelectPreset {
            preset: "Boost".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused, "{refused:?}");
    assert!(
        refused.message.contains("equalizer band 0"),
        "{}",
        refused.message
    );
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert_eq!(
        app.lane_preset(DeviceDirection::Output)
            .map(|(name, _)| name),
        Some("Base")
    );

    // A device whose remembered preset is Boost is checked on the same output ladder.
    app.state.devices = vec![
        device("cap.speakers", "Speakers", true),
        device("cap.boostphones", "Boostphones", false),
        input_device("cap.mic", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    app.settings.remember_device_preset(
        "cap.boostphones",
        "Boostphones",
        "Boost",
        "headphone",
        DeviceDirection::Output,
    );
    let refused = error(
        app,
        McpOp::SelectOutputDevice {
            device: "Boostphones".to_owned(),
        },
    );
    assert_eq!(refused.code, McpErrorCode::Refused, "{refused:?}");
    assert!(
        refused.message.contains("Boostphones") && refused.message.contains("equalizer band 0"),
        "{}",
        refused.message
    );
    assert_eq!(app.state.selected_output, Some(0));
    assert_eq!(app.state.direction, DeviceDirection::Input);
}

#[test]
fn list_apps_exposes_only_the_rule_name_and_never_falls_back_to_binary_or_flatpak() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let mut rules = crossfx_core::AppRules::default();
    let named = AppKey {
        binary: "secret-named-binary".to_owned(),
        name: "Player".to_owned(),
        flatpak: "org.secret.Named".to_owned(),
    };
    let binary_only = AppKey {
        binary: "secret-binary-only".to_owned(),
        name: String::new(),
        flatpak: String::new(),
    };
    let flatpak_only = AppKey {
        binary: String::new(),
        name: " \u{200B}".to_owned(),
        flatpak: "org.secret.FlatpakOnly".to_owned(),
    };
    for key in [&named, &binary_only, &flatpak_only] {
        rules.apps.push(crossfx_core::AppRule {
            key: key.clone(),
            output_preset: String::new(),
            input_preset: String::new(),
            last_seen: 1,
        });
    }
    app.replace_app_rules_for_tests(rules);
    app.receive(crossfx_core::messages::AudioToUi::AppStreams(
        [&named, &binary_only, &flatpak_only]
            .into_iter()
            .enumerate()
            .map(|(index, key)| crossfx_core::messages::AppStream {
                id: index as u32 + 1,
                direction: DeviceDirection::Output,
                app: key.clone(),
                route: None,
            })
            .collect(),
    ));
    let listed = ok(app, McpOp::ListApps);
    let apps = listed["apps"].as_array().expect("apps");
    assert_eq!(apps.len(), 1, "{listed}");
    assert_eq!(apps[0]["name"], "Player");
    let text = listed.to_string();
    for secret in [
        "secret-named-binary",
        "org.secret.Named",
        "secret-binary-only",
        "org.secret.FlatpakOnly",
    ] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
}

#[test]
fn invisible_characters_are_filtered_from_names_and_unknown_fields_are_cleaned_and_capped() {
    let hidden = [
        "\u{202E}",
        "\u{200B}",
        "\u{0600}",
        "\u{0605}",
        "\u{06DD}",
        "\u{070F}",
        "\u{0890}",
        "\u{0891}",
        "\u{08E2}",
        "\u{061C}",
        "\u{180E}",
        "\u{2060}",
        "\u{13440}",
        "\u{13455}",
    ];
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let decorated = format!("Speakers{}", hidden.concat());
    app.state.devices = vec![
        device("cap.secret", &decorated, true),
        input_device("cap.mic", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    let devices = ok(app, McpOp::ListDevices);
    assert_eq!(devices["devices"][0]["name"], "Speakers");
    let devices_text = devices.to_string();
    for invisible in hidden {
        assert!(
            !devices_text.contains(invisible),
            "leaked {invisible:?}: {devices_text}"
        );
    }

    // A queued schema error for a crafted huge key with bidi/invisible characters is cleaned and
    // capped rather than echoed whole.
    let huge = format!("bad{}{}", hidden.concat(), "x".repeat(10_000));
    let error = crate::mcp::schema::parse_tool("set_power", &json!({huge: true}))
        .expect_err("unknown field");
    assert!(error.message.len() < 200, "{}", error.message);
    for invisible in hidden {
        assert!(
            !error.message.contains(invisible),
            "leaked {invisible:?}: {}",
            error.message
        );
    }
    assert!(error.message.contains("bad"), "{}", error.message);
}

#[test]
fn select_preset_matches_cleaned_names_and_refuses_ambiguous_matches() {
    let mut fixture = fresh_fixture();
    let factory = fixture.dir.path().join("factory");
    let weird = preset_with_bass("A\u{200B}", 0.0);
    crossfx_preset::save(&weird, &factory.join("A\u{200B}.fac")).expect("save weird preset");
    let app = &mut fixture.app;
    app.presets.rescan();
    app.refresh_preset_list();
    let listed = ok(app, McpOp::ListPresets);
    assert!(
        listed["presets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|preset| preset["name"] == "A"),
        "{listed}"
    );
    let selected = ok(
        app,
        McpOp::SelectPreset {
            preset: "A".to_owned(),
        },
    );
    assert_eq!(selected["preset"], "A");
    assert_eq!(
        app.state.preset().map(|p| p.name.as_str()),
        Some("A\u{200B}")
    );

    // A second invisible variant makes the cleaned name ambiguous.
    let mut fixture = fresh_fixture();
    let factory = fixture.dir.path().join("factory");
    crossfx_preset::save(
        &preset_with_bass("B\u{200B}", 0.0),
        &factory.join("B\u{200B}.fac"),
    )
    .expect("save first");
    crossfx_preset::save(
        &preset_with_bass("B\u{200C}", 0.0),
        &factory.join("B\u{200C}.fac"),
    )
    .expect("save second");
    let app = &mut fixture.app;
    app.presets.rescan();
    app.refresh_preset_list();
    let refusal = error(
        app,
        McpOp::SelectPreset {
            preset: "B".to_owned(),
        },
    );
    assert_eq!(refusal.code, McpErrorCode::Refused);
    assert!(
        refusal.message.contains("More than one preset"),
        "{}",
        refusal.message
    );
}

#[test]
fn device_labels_disambiguate_duplicates_and_raw_names_are_refused() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.state.devices = vec![
        device("cap.first-secret", "Speakers", true),
        device("cap.second-secret", "Speakers", false),
        device("cap.third-secret", "Speakers", false),
        input_device("cap.mic", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;

    let listed = ok(app, McpOp::ListDevices);
    let names: Vec<&str> = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| device["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Speakers", "Speakers (2)", "Speakers (3)"]);
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(
        status["output_devices"],
        json!(["Speakers", "Speakers (2)", "Speakers (3)"])
    );
    for secret in ["cap.first-secret", "cap.second-secret", "cap.third-secret"] {
        assert!(!listed.to_string().contains(secret), "{listed}");
        assert!(!status.to_string().contains(secret), "{status}");
    }

    let chosen = ok(
        app,
        McpOp::SelectOutputDevice {
            device: "Speakers (2)".to_owned(),
        },
    );
    assert_eq!(chosen["device"], "Speakers (2)");
    assert_eq!(app.state.selected_output, Some(1));

    // Raw endpoint/node names are never accepted, even when they are the only matching text.
    for raw in ["cap.first-secret", "cap.second-secret", "Speakers (1)"] {
        let refused = error(
            app,
            McpOp::SelectOutputDevice {
                device: raw.to_owned(),
            },
        );
        assert_eq!(refused.code, McpErrorCode::NotFound, "{raw}: {refused:?}");
        assert_eq!(app.state.selected_output, Some(1));
    }

    // An uncleaned description (with its trailing space) is not a display label and is not found.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.state.devices = vec![
        device("cap.shared-a", "Shared ", true),
        device("cap.shared-b", "Shared ", false),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    let raw = error(
        app,
        McpOp::SelectOutputDevice {
            device: "Shared ".to_owned(),
        },
    );
    assert_eq!(raw.code, McpErrorCode::NotFound);
    assert_eq!(app.state.selected_output, Some(0));
    // Its exact cleaned label is accepted and selects the first of the duplicates.
    let chosen = ok(
        app,
        McpOp::SelectOutputDevice {
            device: "Shared".to_owned(),
        },
    );
    assert_eq!(chosen["device"], "Shared");
    assert_eq!(app.state.selected_output, Some(0));
}

#[test]
fn user_actions_setting_the_same_value_make_it_the_new_ceiling_while_assistant_raises_do_not() {
    // Restore Defaults: assistant lowered master from the user's +6 to 0; restore sets 0 again.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    assert_eq!(ok(app, McpOp::SetMasterGain { db: 0.0 })["applied"], 0.0);
    assert_eq!(
        ok(app, McpOp::GetStatus)["limits"]["master_gain_db"]["ceiling"],
        6.0
    );
    app.handle(&[UiAction::RestoreDefaults]);
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], 0.0);
    let raise = ok(app, McpOp::SetMasterGain { db: 3.0 });
    assert_eq!(raise["applied"], 0.0);
    assert!(
        raise["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );

    // Undo Preset Changes reloading the same unchanged values.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let flat = app
        .state
        .presets
        .iter()
        .position(|preset| preset.name == "Flat")
        .unwrap();
    app.handle(&[UiAction::SelectPreset(flat)]);
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    let _ = ok(app, McpOp::SetMasterGain { db: 0.0 });
    app.handle(&[UiAction::UndoPresetChanges]);
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], 0.0);
    let raise = ok(app, McpOp::SetMasterGain { db: 3.0 });
    assert_eq!(raise["applied"], 0.0);
    assert!(
        raise["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );

    // Selecting the Flat preset (bass 0, the value the assistant already lowered to).
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
    let _ = ok(app, McpOp::SetBass { db: 0.0 });
    let flat = app
        .state
        .presets
        .iter()
        .position(|preset| preset.name == "Flat")
        .unwrap();
    app.handle(&[UiAction::SelectPreset(flat)]);
    let raise = ok(app, McpOp::SetBass { db: 3.0 });
    assert_eq!(raise["applied"], 0.0);
    assert!(
        raise["limited_by"]
            .as_array()
            .unwrap()
            .contains(&json!("ceiling"))
    );
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["limits"]["bass_db"]["ceiling"], 0.0);

    // Repeating the same assistant request never raises the ceiling either.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let first = ok(app, McpOp::SetMasterGain { db: -5.0 });
    assert_eq!(first["applied"], -5.0);
    let again = ok(app, McpOp::SetMasterGain { db: -5.0 });
    assert_eq!(again["applied"], -5.0);
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["limits"]["master_gain_db"]["ceiling"], 0.0);
}

#[test]
fn device_selection_and_parity_change_make_same_values_the_new_ceiling() {
    // Selecting another device without changing any governed value (it remembers no preset).
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let _ = ok(app, McpOp::GetStatus);
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    assert_eq!(ok(app, McpOp::SetMasterGain { db: 0.0 })["applied"], 0.0);
    assert_eq!(
        ok(app, McpOp::GetStatus)["limits"]["master_gain_db"]["ceiling"],
        6.0
    );
    app.state.devices = vec![
        device("cap.speakers", "Speakers", true),
        device("cap.headphones", "Headphones", false),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    app.handle(&[UiAction::SelectOutput(1)]);
    assert_eq!(app.state.selected_output, Some(1));
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["master_gain_db"], 0.0);
    let ceiling = status["limits"]["master_gain_db"]["ceiling"]
        .as_f64()
        .unwrap();
    approx(ceiling, 0.0);
    let raise = ok(app, McpOp::SetMasterGain { db: 3.0 });
    assert_eq!(raise["applied"], 0.0);
    assert_eq!(raise["limited_by"], json!(["ceiling"]));

    // Moving «Like the original FxSound LLC» to Interface and sound re-reads the controls as
    // Windows does; even where a value stays the same, it becomes the new ceiling.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let _ = ok(app, McpOp::GetStatus);
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    assert_eq!(ok(app, McpOp::SetMasterGain { db: 0.0 })["applied"], 0.0);
    assert_eq!(
        ok(app, McpOp::GetStatus)["limits"]["master_gain_db"]["ceiling"],
        6.0
    );
    app.set_windows_parity(WindowsParity::Sound, false)
        .expect("Interface and sound");
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["master_gain_db"], 0.0);
    let ceiling = status["limits"]["master_gain_db"]["ceiling"]
        .as_f64()
        .unwrap();
    approx(ceiling, 0.0);
    let raise = ok(app, McpOp::SetMasterGain { db: 3.0 });
    assert_eq!(raise["applied"], 0.0);
    assert_eq!(raise["limited_by"], json!(["ceiling"]));
}

#[test]
fn no_op_assistant_writes_skip_actions_and_leave_presets_settings_and_autosave_clean() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let _ = fixture.engine.take_sent();
    app.settings_dirty = false;
    let master = ok(app, McpOp::GetStatus)["master_gain_db"]
        .as_f64()
        .unwrap();
    let same_master = ok(app, McpOp::SetMasterGain { db: master });
    assert_eq!(same_master["applied"], master);
    assert!(same_master["limits"].is_object());
    assert!(
        !app.settings_dirty,
        "a no-op master gain does not dirty settings"
    );
    assert!(
        fixture.engine.take_sent().is_empty(),
        "a no-op writes nothing to the engine"
    );

    // Use a known exact slider value for Bass (2.0 on the 0..10 scale = +3 dB).
    app.state.effects[Effect::Bass as usize] = 2.0;
    app.sync_params_from_state();
    let _ = fixture.engine.take_sent();
    let same_bass = ok(app, McpOp::SetBass { db: 3.0 });
    assert_eq!(same_bass["applied"], 3.0);
    assert_eq!(
        ok(app, McpOp::GetStatus)["preset_modified"],
        false,
        "a no-op bass write does not mark the preset modified"
    );
    assert!(app.autosave_due.is_none());
    assert!(fixture.engine.take_sent().is_empty());

    // The preset is still unmodified, so choosing another one is not blocked.
    let chosen = ok(
        app,
        McpOp::SelectPreset {
            preset: "Flat".to_owned(),
        },
    );
    assert_eq!(chosen["preset"], "Flat");

    // A no-op equalizer write on the freshly selected Flat preset (all bands 0).
    let same_band = ok(
        app,
        McpOp::SetEqBand {
            band: 0,
            gain_db: 0.0,
        },
    );
    assert_eq!(same_band["applied"], 0.0);
    assert_eq!(ok(app, McpOp::GetStatus)["preset_modified"], false);
    assert!(app.autosave_due.is_none());

    // A mixed set_effects call where every field already equals its target changes nothing...
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.state.effects[Effect::Fidelity as usize] = 2.0;
    app.state.effects[Effect::Ambience as usize] = 1.0;
    app.sync_params_from_state();
    let _ = fixture.engine.take_sent();
    let mixed_same = ok(
        app,
        McpOp::SetEffects {
            clarity: Some(2.0),
            ambience: Some(1.0),
            surround: None,
            dynamic_boost: None,
        },
    );
    assert_eq!(mixed_same["requested"]["clarity"], 2.0);
    assert_eq!(mixed_same["applied"]["clarity"], 2.0);
    assert_eq!(mixed_same["applied"]["ambience"], 1.0);
    assert_eq!(ok(app, McpOp::GetStatus)["preset_modified"], false);
    assert!(app.autosave_due.is_none());
    assert!(fixture.engine.take_sent().is_empty());

    // ...and one where only ambience changes reports both fields and modifies the preset.
    let mixed = ok(
        app,
        McpOp::SetEffects {
            clarity: Some(2.0),
            ambience: Some(0.5),
            surround: Some(0.0),
            dynamic_boost: None,
        },
    );
    assert_eq!(mixed["applied"]["clarity"], 2.0);
    assert_eq!(mixed["applied"]["ambience"], 0.5);
    assert_eq!(mixed["applied"]["surround"], 0.0);
    assert_eq!(ok(app, McpOp::GetStatus)["preset_modified"], true);
}

#[test]
fn assistant_device_selection_preserves_the_edit_direction_and_saved_settings() {
    let mut fixture = fresh_fixture();
    let settings_path = fixture.dir.path().join("settings.toml");
    let app = &mut fixture.app;
    app.settings_file = Some(settings_path.clone());
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
    assert_eq!(app.settings.device_direction, DeviceDirection::Input);
    assert_eq!(
        Settings::load_from(&settings_path).device_direction,
        DeviceDirection::Input
    );
    app.state.devices = vec![
        device("cap.speakers", "Speakers", true),
        device("cap.flatphones", "Flatphones", false),
        input_device("cap.mic", "USB Mic"),
    ];
    app.state.selected_output = Some(0);
    app.devices_seen = true;
    app.settings.remember_device_preset(
        "cap.flatphones",
        "Flatphones",
        "Flat",
        "headphone",
        DeviceDirection::Output,
    );
    let chosen = ok(
        app,
        McpOp::SelectOutputDevice {
            device: "Flatphones".to_owned(),
        },
    );
    assert_eq!(chosen["device"], "Flatphones");
    assert_eq!(app.state.selected_output, Some(1));
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert_eq!(app.settings.device_direction, DeviceDirection::Input);
    let saved = Settings::load_from(&settings_path);
    assert_eq!(saved.device_direction, DeviceDirection::Input);
    assert_eq!(saved.output_device_name, "cap.flatphones");
}

#[test]
fn assistant_calls_keep_the_microphone_hold_while_editing_input_and_power_off_releases_once() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.settings.input_enabled = true;
    app.set_window_shown(true);
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
    let held: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert!(
        held.contains(&true),
        "the visible microphone meters hold it awake"
    );
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert!(app.microphone_held);

    // A governed write on the output lane runs in a temporary lane detour; it must not drop the
    // microphone's hold.
    let _ = ok(app, McpOp::SetBass { db: 0.0 });
    let hold_changes: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert!(
        hold_changes.is_empty(),
        "an output-lane assistant write must not toggle KeepInputAwake: {hold_changes:?}"
    );
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert!(app.microphone_held);

    // Turning the power off is global and releases the hold exactly once.
    let _ = ok(app, McpOp::SetPower { on: false });
    let hold_changes: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert_eq!(hold_changes, vec![false]);
    assert_eq!(app.state.direction, DeviceDirection::Input);
    assert!(!app.microphone_held);

    // Manual window changes still switch the hold off and back on.
    let _ = ok(app, McpOp::SetPower { on: true });
    let _ = fixture.engine.take_sent();
    app.set_window_minimised(true);
    let changes: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert_eq!(changes, vec![false]);
    app.set_window_minimised(false);
    let changes: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert_eq!(changes, vec![true]);

    // Selecting a preset from the microphone lane's window also keeps the hold.
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.settings.input_enabled = true;
    app.set_window_shown(true);
    app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
    let _ = fixture.engine.take_sent();
    let _ = ok(
        app,
        McpOp::SelectPreset {
            preset: "Flat".to_owned(),
        },
    );
    let hold_changes: Vec<bool> = fixture
        .engine
        .take_sent()
        .iter()
        .filter_map(|message| match message {
            UiToAudio::KeepInputAwake(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert!(hold_changes.is_empty(), "{hold_changes:?}");
    assert!(app.microphone_held);
}

// ------------------------------------------------------------------------------ the speed mode

#[test]
fn the_speed_mode_is_refused_while_no_script_has_ever_connected() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let before = app.settings.clone();
    for mode in [
        McpSpeedMode::Slowed,
        McpSpeedMode::Speed,
        McpSpeedMode::SlowedReverb,
    ] {
        for rate in [None, Some(0.8)] {
            let err = error(app, speed_mode(mode, rate));
            assert_eq!(err.code, McpErrorCode::Refused);
            assert!(err.message.contains("browser script"), "{}", err.message);
            assert!(err.message.contains("Settings > Browser"));
        }
    }
    assert_eq!(app.settings, before, "nothing was chosen, no rate saved");
    // Normal needs no script.
    let result = ok(app, speed_mode(McpSpeedMode::Normal, None));
    assert_eq!(
        result["speed_mode"],
        json!({
            "mode": "normal",
            "effective": "normal",
            "rate": null,
            "keep_pitch": false,
            "hidden": false,
            "script_connected": false,
        })
    );
}

#[test]
fn the_speed_mode_and_its_rate_are_set_together_or_not_at_all() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    with_a_script(app);
    let result = ok(app, speed_mode(McpSpeedMode::Slowed, Some(0.7)));
    assert_eq!(
        result["speed_mode"],
        json!({
            "mode": "slowed",
            "effective": "slowed",
            "rate": 0.7,
            "keep_pitch": false,
            "hidden": false,
            "script_connected": true,
        })
    );
    assert_eq!(
        result["speed_mode"],
        ok(app, McpOp::GetStatus)["speed_mode"]
    );
    assert_eq!(app.speed_mode(), crossfx_core::SpeedMode::Slowed);

    // The rate of a mode is its own, and stays when none is named.
    let result = ok(app, speed_mode(McpSpeedMode::SlowedReverb, None));
    assert_eq!(result["speed_mode"]["rate"], 0.85);
    let result = ok(app, speed_mode(McpSpeedMode::Slowed, None));
    assert_eq!(result["speed_mode"]["rate"], 0.7);

    // Outside the mode's range: the mode is not chosen either, and the wide range not turned on.
    let before = app.settings.clone();
    for (mode, rate, wide) in [
        (McpSpeedMode::Speed, 2.0, true),
        (McpSpeedMode::Speed, 0.9, false),
        (McpSpeedMode::SlowedReverb, 0.3, true),
        (McpSpeedMode::SlowedReverb, 1.0, false),
    ] {
        let err = error(app, speed_mode(mode, Some(rate)));
        assert_eq!(err.code, McpErrorCode::Invalid);
        let said = &err.message;
        assert!(said.contains(mode.name()), "{said}");
        assert_eq!(said.contains("Wider speed range"), wide, "{said}");
    }
    assert_eq!(app.settings, before);
    app.settings.speed_wide_range = true;
    let result = ok(app, speed_mode(McpSpeedMode::Speed, Some(4.0)));
    assert_eq!(result["speed_mode"]["rate"], 4.0);
}

/// N17-1: a script that has connected before cannot now, with every port held by other programs:
/// the assistant hears of it, and no mode is chosen that nothing would play at.
#[test]
fn a_speed_mode_is_refused_while_the_browser_script_cannot_connect() {
    let holder = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let held = holder.local_addr().expect("its address").port();
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    let mut file = crate::browser::secrets::BrowserFile::new().expect("random source");
    file.script_seen = 1;
    app.serve_the_browser_for_tests(vec![held], file, std::time::Duration::ZERO);
    assert!(app.browser_status().error.is_some());
    assert!(!app.script_never_connected() && !app.script_silent());
    assert_eq!(
        ok(app, McpOp::GetStatus)["speed_mode"]["script_connected"],
        false
    );
    let before = app.settings.clone();
    for (mode, rate) in [
        (McpSpeedMode::Slowed, None),
        (McpSpeedMode::Speed, Some(1.2)),
        (McpSpeedMode::SlowedReverb, None),
    ] {
        let err = error(app, speed_mode(mode, rate));
        assert_eq!(err.code, McpErrorCode::Refused);
        assert!(err.message.contains("cannot connect"), "{}", err.message);
        assert!(
            !err.message.contains(|c: char| c.is_ascii_digit()),
            "no port's number: {}",
            err.message
        );
    }
    assert_eq!(app.settings, before, "nothing was chosen, no rate saved");
    // Normal asks nothing of the script.
    let result = ok(app, speed_mode(McpSpeedMode::Normal, None));
    assert_eq!(result["speed_mode"]["script_connected"], false);
    app.stop_the_browser_server();
}

#[test]
fn a_speed_mode_with_the_power_off_is_chosen_and_says_that_it_is_not_in_effect() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    with_a_script(app);
    let _ = ok(app, McpOp::SetPower { on: false });
    let result = ok(app, speed_mode(McpSpeedMode::Speed, None));
    assert_eq!(result["speed_mode"]["mode"], "speed");
    assert_eq!(result["speed_mode"]["effective"], "normal");
    let _ = ok(app, McpOp::SetPower { on: true });
    assert_eq!(
        ok(app, McpOp::GetStatus)["speed_mode"]["effective"],
        "speed"
    );

    app.set_speed_modes_off(true);
    for mode in [McpSpeedMode::Normal, McpSpeedMode::Slowed] {
        let err = error(app, speed_mode(mode, None));
        assert_eq!(err.code, McpErrorCode::Refused);
        assert_eq!(err.message, SPEED_MODES_HIDDEN);
    }
    let status = ok(app, McpOp::GetStatus);
    assert_eq!(status["speed_mode"]["mode"], "speed");
    assert_eq!(status["speed_mode"]["effective"], "normal");
    assert_eq!(status["speed_mode"]["hidden"], true);
}

/// The speed mode is no way round the envelope: neither the levels nor their ceilings move, and
/// the reverb comes at the strength the user set.
#[test]
fn a_speed_mode_moves_no_level_and_no_ceiling() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    with_a_script(app);
    app.settings.set_reverb_strength(40);
    // A level below its ceiling: a mode that counted as the user's change would lose the ceiling.
    let _ = ok(app, McpOp::SetMasterGain { db: -10.0 });
    let before = ok(app, McpOp::GetStatus);
    let reverb = app.settings.reverb_config();
    for mode in [
        McpSpeedMode::SlowedReverb,
        McpSpeedMode::Speed,
        McpSpeedMode::Normal,
        McpSpeedMode::SlowedReverb,
    ] {
        let _ = ok(app, speed_mode(mode, None));
        let after = ok(app, McpOp::GetStatus);
        for key in [
            "limits",
            "master_gain_db",
            "effects",
            "eq_bands",
            "preset",
            "preset_modified",
        ] {
            assert_eq!(after[key], before[key], "{mode:?}: {key}");
        }
    }
    assert_eq!(app.settings.reverb_strength().percent(), 40);
    assert_eq!(app.settings.reverb_config(), reverb);
}

#[test]
fn the_status_tells_nothing_of_the_sites_the_port_or_the_key() {
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    with_a_script(app);
    let site = crossfx_core::site_rules::normalise_site("secret-site.example").expect("a site");
    app.settings
        .speed_site_rules
        .add(crossfx_core::SiteRule::new(
            &site,
            crossfx_core::SpeedMode::Slowed,
            None,
        ))
        .expect("added");
    let status = ok(app, McpOp::GetStatus);
    let keys: Vec<&str> = status["speed_mode"]
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "effective",
            "hidden",
            "keep_pitch",
            "mode",
            "rate",
            "script_connected"
        ]
    );
    let text = status.to_string();
    for secret in ["secret-site", "rules", "127.0.0.1", "\"key\"", "/install/"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[test]
fn the_sound_mode_names_what_carries_the_output() {
    use crossfx_core::audio_mode::{Entry, ModeFacts, resolve};
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], Value::Null);
    let mut resolution = resolve(&crossfx_core::AudioMode::Auto, &ModeFacts::default());
    for (effective, name) in [
        (Some(Entry::Apo), "apo"),
        (Some(Entry::Cable), "cable"),
        (Some(Entry::FxsoundCrossfx), "driver"),
        (Some(Entry::FxsoundOther), "driver"),
        (None, "none"),
    ] {
        resolution.effective = effective;
        app.audio_mode = Some(resolution.clone());
        let said = ok(app, McpOp::GetStatus)["sound_mode"].clone();
        if crossfx_core::PLATFORM.audio_modes {
            assert_eq!(said, name);
        } else {
            assert_eq!(said, Value::Null, "Linux has no sound modes");
        }
    }
    if crossfx_core::PLATFORM.audio_modes {
        resolution.effective = Some(Entry::Apo);
        app.audio_mode = Some(resolution);
        // VH-3: without the power the sound goes straight to the device.
        app.handle(&[UiAction::TogglePower]);
        let status = ok(app, McpOp::GetStatus);
        assert_eq!(status["power"], false);
        assert_eq!(status["sound_mode"], "none");
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], "apo");
        app.settings
            .set_lane_enabled(DeviceDirection::Output, false);
        assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], "none");
    }
}

/// N17-2: a microphone held in exclusive mode stops the microphone's lane alone.
#[test]
fn the_sound_mode_is_of_the_output_whatever_holds_the_microphone() {
    use crossfx_audio::AudioError;
    use crossfx_core::audio_mode::{Entry, ModeFacts, resolve};
    if !crossfx_core::PLATFORM.audio_modes {
        return;
    }
    let trouble = |app: &mut App, direction, error: &AudioError| {
        assert!(app.lane_trouble_heard(Some(direction), &error.to_string()));
    };
    let mut resolution = resolve(&crossfx_core::AudioMode::Auto, &ModeFacts::default());
    resolution.effective = Some(Entry::Apo);
    let mut fixture = fresh_fixture();
    let app = &mut fixture.app;
    app.audio_mode = Some(resolution);
    let held = AudioError::VirtualDeviceInExclusiveUse;
    trouble(app, DeviceDirection::Input, &held);
    assert!(app.exclusive_hold()[1].is_some() && app.modes_halt().is_some());
    assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], "apo");
    for error in [
        held,
        AudioError::SteppedAsideForAnotherSession,
        AudioError::SteppedAsideForAnotherProgram,
    ] {
        trouble(app, DeviceDirection::Output, &error);
        assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], "none", "{error}");
        app.lane_processes(DeviceDirection::Output);
        assert_eq!(ok(app, McpOp::GetStatus)["sound_mode"], "apo");
    }
}
