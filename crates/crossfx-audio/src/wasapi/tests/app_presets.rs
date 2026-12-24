//! Presets by application on Windows (item 3.6, design S): engine side, against the fake system
//! (no real session, meter, window or process is touched).

use super::*;
use crossfx_core::AppKey;
use crossfx_core::messages::{AppRoute, AppStream, RouteParams};

fn key(binary: &str) -> AppKey {
    AppKey {
        binary: binary.to_owned(),
        name: String::new(),
        flatpak: String::new(),
    }
}

fn rule_route(app: &AppKey) -> AppRoute {
    AppRoute {
        direction: DeviceDirection::Output,
        app: app.clone(),
        preset: "Gaming".to_owned(),
        params: RouteParams::Output(DspParams::default()),
        chain: String::new(),
    }
}

fn meter(peak: f32, master: f32, muted: bool, channel_max: f32) -> super::SessionMeter {
    super::SessionMeter {
        peak,
        muted,
        master,
        channel_max,
    }
}

fn loud() -> Option<super::SessionMeter> {
    Some(meter(0.8, 1.0, false, 1.0))
}

fn sound(pid: u32, active: bool, meter: Option<super::SessionMeter>) -> super::SessionSound {
    super::SessionSound { pid, active, meter }
}

fn in_force(messages: &[AudioToUi]) -> Vec<Option<AppKey>> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::AppInForce(app) => Some(app.clone()),
            _ => None,
        })
        .collect()
}

fn stream_lists(messages: &[AudioToUi]) -> Vec<Vec<AppStream>> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::AppStreams(list) => Some(list.clone()),
            _ => None,
        })
        .collect()
}

fn last_binary(list: &[AppStream]) -> Option<&str> {
    list.first().map(|stream| stream.app.binary.as_str())
}

/// A started harness watching the output lane's virtual endpoint.
fn watching() -> (Harness, String) {
    let mut h = harness();
    h.start();
    h.forget();
    let endpoint = h
        .fake()
        .watched_apps
        .clone()
        .expect("the lane's virtual endpoint is watched");
    (h, endpoint)
}

#[test]
fn no_meter_is_read_without_rules_and_who_plays_is_still_reported() {
    let (mut h, endpoint) = watching();
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, true, loud())]);
    h.fake().playback_asked = 0;
    h.fake().playback_meters_asked = 0;
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    assert!(in_force(&messages).is_empty(), "{messages:?}");
    let lists = stream_lists(&messages);
    let list = lists.last().expect("who plays is reported");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].direction, DeviceDirection::Output);
    assert_eq!(list[0].app.binary, "game.exe");
    assert_eq!(list[0].app.name, "game");
    assert_eq!(list[0].route, None);
    assert!(h.fake().playback_asked > 0);
    assert_eq!(h.fake().playback_meters_asked, 0, "no rule: no meters read");
}

#[test]
fn a_repeated_unchanged_rule_list_does_not_wake_the_chooser_or_read_sessions() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    let rules = vec![rule_route(&game)];
    h.send(UiToAudio::SetAppRoutes(rules.clone()));
    let messages = h.messages();
    assert!(
        in_force(&messages)
            .iter()
            .any(|app| app.as_ref().is_some_and(|app| app.binary == "game.exe")),
        "{messages:?}"
    );
    h.fake().playback_asked = 0;
    h.fake().playback_meters_asked = 0;
    // The same rule list with other parameters (they are the route's, not the chooser's).
    let mut same_rules = rules;
    same_rules[0].params = RouteParams::Output(DspParams {
        num_bands: 5,
        ..DspParams::default()
    });
    h.send(UiToAudio::SetAppRoutes(same_rules));
    assert_eq!(h.fake().playback_asked, 0, "the chooser was not woken");
    assert_eq!(
        h.fake().playback_meters_asked,
        0,
        "sessions were not asked again"
    );
    assert!(
        h.messages().is_empty(),
        "no AppInForce or AppStreams was sent again"
    );
}

#[test]
fn a_rule_reads_meters_and_puts_the_playing_app_in_force() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, true, loud())]);
    h.tick(Duration::from_millis(200));
    h.forget();
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    let messages = h.messages();
    assert!(h.fake().playback_meters_asked >= 1, "a rule reads meters");
    let told = in_force(&messages);
    assert_eq!(told.len(), 1, "{messages:?}");
    assert_eq!(
        told[0].as_ref().map(|app| app.binary.as_str()),
        Some("game.exe")
    );
}

#[test]
fn a_quiet_session_at_one_percent_is_not_heard_and_does_not_take_over() {
    let (mut h, endpoint) = watching();
    let music = key("music.exe");
    let chat = key("chat.exe");
    h.fake().names.insert(100, "music.exe".to_owned());
    h.fake().names.insert(200, "chat.exe".to_owned());
    h.fake().front_pid = Some(200);
    h.fake().app_sessions.insert(
        endpoint.clone(),
        vec![
            sound(100, true, loud()),
            // Peak 0.05 at 1 % volume: 0.0005, below −60 dBFS.
            sound(200, true, Some(meter(0.05, 0.01, false, 1.0))),
        ],
    );
    h.send(UiToAudio::SetAppRoutes(vec![
        rule_route(&music),
        rule_route(&chat),
    ]));
    // Music starts alone (first observation): takes over.
    let messages = h.messages();
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("music.exe"),
        "{messages:?}"
    );
    h.forget();
    // Chat is in front for 3 s, but at 1 % it is not heard: music stays in force.
    h.tick(Duration::from_secs(3));
    assert!(in_force(&h.messages()).is_empty());
    // Full volume: heard now, front held: chat takes over.
    h.fake().app_sessions.insert(
        endpoint,
        vec![sound(100, true, loud()), sound(200, true, loud())],
    );
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("chat.exe"),
        "{messages:?}"
    );
}

#[test]
fn zero_channel_volume_is_not_heard() {
    let (mut h, endpoint) = watching();
    let music = key("music.exe");
    let chat = key("chat.exe");
    h.fake().names.insert(100, "music.exe".to_owned());
    h.fake().names.insert(200, "chat.exe".to_owned());
    h.fake().front_pid = Some(200);
    // Chat's channels are all at 0: peak 1, master 1, loudest channel 0.
    h.fake().app_sessions.insert(
        endpoint.clone(),
        vec![
            sound(100, true, loud()),
            sound(200, true, Some(meter(1.0, 1.0, false, 0.0))),
        ],
    );
    h.send(UiToAudio::SetAppRoutes(vec![
        rule_route(&music),
        rule_route(&chat),
    ]));
    h.forget();
    h.tick(Duration::from_secs(3));
    assert!(
        in_force(&h.messages()).is_empty(),
        "chat with channels at 0 is not heard"
    );
}

#[test]
fn own_and_zero_pid_sessions_are_left_out() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .names
        .insert(std::process::id(), "crossfx.exe".to_owned());
    h.fake().names.insert(0, "system.exe".to_owned());
    h.fake().app_sessions.insert(
        endpoint,
        vec![
            sound(0, true, loud()),
            sound(std::process::id(), true, loud()),
            sound(100, true, loud()),
        ],
    );
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    let list = lists.last().expect("streams");
    assert_eq!(list.len(), 1);
    assert_eq!(last_binary(list), Some("game.exe"));
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("game.exe")
    );
}

#[test]
fn a_failed_listing_holds_the_choice_for_three_seconds_then_nobody() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, true, loud())]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    assert!(!in_force(&h.messages()).is_empty(), "game took over");
    h.forget();
    h.fake().playback_fails = true;
    for _ in 0..15 {
        h.tick(Duration::from_millis(200));
        assert!(in_force(&h.messages()).is_empty(), "held before 3 s");
    }
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    assert_eq!(in_force(&messages), vec![None], "nobody after 3 s");
    let lists = stream_lists(&messages);
    assert!(
        lists.last().is_some_and(Vec::is_empty),
        "no streams while nobody"
    );
    // The listing works again: the game's rule takes over fresh.
    h.fake().playback_fails = false;
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    assert_eq!(
        in_force(&messages)
            .last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("game.exe")
    );
}

#[test]
fn a_listing_that_failed_once_is_asked_again_at_the_next_tick() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    let music = key("music.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake().names.insert(200, "music.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, true, loud())]);
    h.send(UiToAudio::SetAppRoutes(vec![
        rule_route(&game),
        rule_route(&music),
    ]));
    h.forget();
    h.fake().playback_fails = true;
    h.tick(Duration::from_millis(200));
    assert!(h.messages().is_empty(), "held");
    // Meanwhile the game closed and the player began.
    h.fake().playback_fails = false;
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(200, true, loud())]);
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    assert_eq!(
        lists.last().and_then(|list| last_binary(list)),
        Some("music.exe"),
        "who plays is read again at once"
    );
}

#[test]
fn a_meter_that_cannot_be_read_counts_active_as_heard() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, None)]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    let messages = h.messages();
    assert_eq!(
        in_force(&messages)
            .last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("game.exe")
    );
}

#[test]
fn a_detached_lane_or_the_original_running_is_nobody_and_sleep_freezes() {
    // Detached.
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    assert!(!in_force(&h.messages()).is_empty());
    h.forget();
    h.send(UiToAudio::DetachLane(DeviceDirection::Output));
    assert_eq!(
        in_force(&h.messages()),
        vec![None],
        "nobody is reported as the lane detaches, before the next tick"
    );
    h.tick(Duration::from_millis(200));
    assert!(
        in_force(&h.messages()).is_empty(),
        "the disabled lane sends no second nobody"
    );
    assert_eq!(h.fake().watched_apps, None);

    // Yielded to the original FxSound.
    let (mut h, endpoint) = watching();
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    assert!(!in_force(&h.messages()).is_empty());
    h.forget();
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.event(Event::Session(fxsound().id));
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    assert!(in_force(&messages).contains(&None), "{messages:?}");
    assert_eq!(h.fake().watched_apps, None);

    // Asleep: the choice is frozen and no timer runs.
    let (mut h, endpoint) = watching();
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    assert!(!in_force(&h.messages()).is_empty());
    h.forget();
    h.send(UiToAudio::SystemSleeping(true));
    h.fake().app_sessions.clear();
    h.tick(Duration::from_secs(5));
    assert!(
        in_force(&h.messages()).is_empty(),
        "frozen while asleep: no switch to nobody"
    );
}

#[test]
fn the_names_worker_description_replaces_the_program_name() {
    let (mut h, endpoint) = watching();
    let path = r"C:\Games\bf6.exe";
    h.fake().paths.insert(100, path.to_owned());
    h.fake().names.insert(100, "bf6.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, true, loud())]);
    let game = key("bf6.exe");
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    assert_eq!(lists.last().unwrap()[0].app.name, "bf6");
    assert!(
        h.fake()
            .name_requests
            .lock()
            .unwrap()
            .contains(&path.to_owned()),
        "the path was sent to the names worker"
    );
    h.forget();
    h.fake()
        .name_answers
        .lock()
        .unwrap()
        .insert(path.to_owned(), Some("Battlefield 6".to_owned()));
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    assert_eq!(lists.last().unwrap()[0].app.name, "Battlefield 6");
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.name.as_str()),
        Some("Battlefield 6"),
        "the rule in force carries the description too: {messages:?}"
    );
}

#[test]
fn a_specific_follow_route_masks_a_generic_preset_route_and_its_change_is_noticed() {
    let (mut h, endpoint) = watching();
    let actual = key("Discord");
    let generic = AppKey {
        binary: String::new(),
        name: "Discord".to_owned(),
        flatpak: String::new(),
    };
    let specific = key("Discord");
    h.fake().names.insert(100, "Discord".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    let generic_route = AppRoute {
        direction: DeviceDirection::Output,
        app: generic,
        preset: "Gaming".to_owned(),
        params: RouteParams::Output(DspParams::default()),
        chain: String::new(),
    };
    let follow_route = AppRoute {
        direction: DeviceDirection::Output,
        app: specific,
        preset: String::new(),
        params: RouteParams::Output(DspParams::default()),
        chain: String::new(),
    };
    h.send(UiToAudio::SetAppRoutes(vec![
        generic_route.clone(),
        follow_route,
    ]));
    let messages = h.messages();
    assert!(
        in_force(&messages).iter().all(Option::is_none),
        "the specific follow route wins and claims nothing: {messages:?}"
    );
    // The rule list changes while the application keeps playing: the generic rule acts at once.
    h.forget();
    h.send(UiToAudio::SetAppRoutes(vec![generic_route]));
    let messages = h.messages();
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some(actual.binary.as_str()),
        "{messages:?}"
    );
}

#[test]
fn a_follow_only_rule_reads_no_meters_and_claims_nobody() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    h.fake().playback_meters_asked = 0;
    let follow = AppRoute {
        direction: DeviceDirection::Output,
        app: game,
        preset: String::new(),
        params: RouteParams::Output(DspParams::default()),
        chain: String::new(),
    };
    h.send(UiToAudio::SetAppRoutes(vec![follow]));
    let messages = h.messages();
    assert!(
        in_force(&messages).iter().all(Option::is_none),
        "a follow-only rule claims nobody: {messages:?}"
    );
    assert_eq!(
        h.fake().playback_meters_asked,
        0,
        "no rule names a preset: no meter is read"
    );
    // Who plays is still reported while the lane runs.
    let lists = stream_lists(&messages);
    assert_eq!(lists.last().map(Vec::len), Some(1));
    assert_eq!(lists.last().unwrap()[0].app.binary, "game.exe");
}

#[test]
fn inactive_sessions_are_not_running_but_stay_in_the_chooser_facts() {
    let (mut h, endpoint) = watching();
    let game = key("game.exe");
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake().names.insert(200, "music.exe".to_owned());
    // An inactive stream alone: not listed as playing, and its rule does not take over.
    h.fake()
        .app_sessions
        .insert(endpoint.clone(), vec![sound(100, false, None)]);
    h.send(UiToAudio::SetAppRoutes(vec![rule_route(&game)]));
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    assert!(
        in_force(&messages).iter().all(Option::is_none),
        "{messages:?}"
    );
    assert!(
        stream_lists(&messages).iter().all(Vec::is_empty),
        "an inactive session is not a running application: {messages:?}"
    );
    // A pair: only the active session is listed.
    h.fake().app_sessions.insert(
        endpoint.clone(),
        vec![sound(100, false, None), sound(200, true, loud())],
    );
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    let list = lists.last().expect("the active session is listed");
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].app.binary, "music.exe");
    // The game becomes active: it is listed now and its rule takes over.
    h.fake()
        .app_sessions
        .insert(endpoint, vec![sound(100, true, loud())]);
    h.tick(Duration::from_millis(200));
    let messages = h.messages();
    let lists = stream_lists(&messages);
    let list = lists.last().expect("the now-active game is listed");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].app.binary, "game.exe");
    let told = in_force(&messages);
    assert_eq!(
        told.last()
            .and_then(|app| app.as_ref())
            .map(|app| app.binary.as_str()),
        Some("game.exe")
    );
}

#[test]
fn no_session_volume_or_mute_setter_exists_in_the_crate() {
    fn collect(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read source");
        for forbidden in [
            [".Set", "MasterVolume("].concat(),
            [".Set", "ChannelVolume("].concat(),
            [".Set", "AllVolumes("].concat(),
            [".Set", "Mute("].concat(),
        ] {
            assert!(
                !text.contains(&forbidden),
                "{} contains {forbidden}: sessions are read only",
                file.display()
            );
        }
    }
}
