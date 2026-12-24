//! The controller's side of per-application presets, driven end to end through a stand-in engine:
//! rules in, the engine's streams in, `SetAppRoutes` out.

use super::*;
use crate::app::voice_store_for_tests;
use crate::audio_link::FakeEngine;
use crossfx_core::messages::AudioToUi;
use crossfx_core::{DenoiseLevel, Effect, EqBand, NoiseSuppressionOverride, Settings, scale};
use crossfx_preset::PresetStore;
use crossfx_ui::UiAction;
use std::path::Path;

const OUT: DeviceDirection = DeviceDirection::Output;
const IN: DeviceDirection = DeviceDirection::Input;

fn key(binary: &str, name: &str, flatpak: &str) -> AppKey {
    AppKey {
        binary: binary.to_owned(),
        name: name.to_owned(),
        flatpak: flatpak.to_owned(),
    }
}

/// The three applications of the example the feature was asked for.
fn battlefield() -> AppKey {
    key("bf6.exe", "Battlefield 6", "")
}

fn brave() -> AppKey {
    key("brave", "Brave", "")
}

fn discord() -> AppKey {
    key("Discord", "Discord", "com.discordapp.Discord")
}

fn stream(id: u32, direction: DeviceDirection, app: &AppKey) -> AppStream {
    AppStream {
        id,
        direction,
        app: app.clone(),
        route: None,
    }
}

/// `Gaming`'s curve on the ten default bands: a lift at the bottom, a cut at the top.
fn gaming_curve() -> Vec<EqBand> {
    let mut bands = crossfx_core::eq::default_bands();
    bands[0].boost_db = 5.0;
    bands[9].boost_db = -3.0;
    bands
}

/// The speakers' presets: a flat `Music`, a bass-heavy `Gaming` on ten bands, and `Volume Boost`
/// — Dynamic Boost past the slider's dead top, on a five-band curve the user's ten bands have to
/// be fitted from.
fn music_presets(dir: &Path) -> PresetStore {
    let factory = dir.join("factory");
    std::fs::create_dir_all(&factory).expect("factory directory");
    let mut gaming = Preset {
        name: "Gaming".to_owned(),
        eq_bands: gaming_curve(),
        ..Preset::default()
    };
    gaming.set_effect(Effect::Bass, 0.6);
    let mut boost = Preset {
        name: "Volume Boost".to_owned(),
        eq_bands: vec![
            EqBand::new(62.5, 4.0),
            EqBand::new(250.0, 1.0),
            EqBand::new(1000.0, 0.0),
            EqBand::new(4000.0, 2.0),
            EqBand::new(16000.0, 3.0),
        ],
        ..Preset::default()
    };
    boost.set_effect(Effect::DynamicBoost, 0.9);
    let music = Preset {
        name: "Music".to_owned(),
        ..Preset::default()
    };
    for preset in [music, gaming, boost] {
        crossfx_preset::save(&preset, &factory.join(format!("{}.fac", preset.name)))
            .expect("write");
    }
    let mut store = PresetStore::with_dirs(vec![factory], dir.join("user"));
    store.rescan();
    store
}

/// The microphone's: `Clean`, and `Headset` with 4 dB of makeup on the podcast chain.
fn voice_presets(dir: &Path) -> crossfx_preset::InputPresetStore {
    voice_store_for_tests(
        &[
            InputPreset {
                name: "Clean".to_owned(),
                ..InputPreset::default()
            },
            InputPreset {
                name: "Headset".to_owned(),
                makeup_db: 4.0,
                chain: "podcast".to_owned(),
                ..InputPreset::default()
            },
        ],
        &dir.join("voice-factory"),
        dir.join("user").join("Input"),
    )
}

/// An app started the way the real one starts, against a stand-in engine: the speakers on
/// `Music` with a 2 dB master gain, a balance and some levelling, the microphone on `Clean`, both
/// lanes on, the window on the speakers. What start-up said is taken already.
fn started() -> (App, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("scratch directory");
    let mut settings = Settings {
        output_preset: "Music".to_owned(),
        input_preset: "Clean".to_owned(),
        master_gain: 2.0,
        balance: -1.5,
        volume_leveling: 1.0,
        ..Settings::default()
    };
    settings.set_lane_enabled(IN, true);
    let engine = FakeEngine::new();
    let mut app = App::start_for_tests(
        settings,
        music_presets(dir.path()),
        voice_presets(dir.path()),
        &engine,
    );
    let _ = engine.take_sent();
    let _ = engine.take_events();
    let _ = app.drain_events();
    (app, engine, dir)
}

/// The engine reports these streams, and the app takes the report.
fn play(app: &mut App, engine: &FakeEngine, streams: Vec<AppStream>) {
    engine.feed(AudioToUi::AppStreams(streams));
    app.poll_audio();
}

/// Every `SetAppRoutes` the engine was sent since the last look, in order.
fn routes_sent(engine: &FakeEngine) -> Vec<Vec<AppRoute>> {
    engine
        .take_sent()
        .into_iter()
        .filter_map(|message| match message {
            UiToAudio::SetAppRoutes(routes) => Some(routes),
            _ => None,
        })
        .collect()
}

/// The one `SetAppRoutes` the engine was sent since the last look.
fn the_routes_sent(engine: &FakeEngine) -> Vec<AppRoute> {
    let mut sent = routes_sent(engine);
    assert_eq!(sent.len(), 1, "one SetAppRoutes: {sent:?}");
    sent.remove(0)
}

/// The last `SetAppRoutes` the engine was sent since the last look.
fn the_last_routes_sent(engine: &FakeEngine) -> Vec<AppRoute> {
    routes_sent(engine)
        .pop()
        .expect("at least one SetAppRoutes")
}

/// The entries of `routes` that name a preset, as `(lane, application, preset)`, in their order.
fn presets_of(routes: &[AppRoute]) -> Vec<(DeviceDirection, AppKey, &str)> {
    routes
        .iter()
        .filter(|route| !route.preset.is_empty())
        .map(|route| (route.direction, route.app.clone(), route.preset.as_str()))
        .collect()
}

/// The preset the engine runs a stream of `app` through in `direction`, given `routes`: the one
/// the most specific entry of that lane names, as `Rules::preset_for` in `crossfx-audio` picks it
/// — `None` for an entry that follows the lane, and for none at all.
fn engine_choice<'a>(
    routes: &'a [AppRoute],
    direction: DeviceDirection,
    app: &AppKey,
) -> Option<&'a str> {
    let lane: Vec<&AppRoute> = routes
        .iter()
        .filter(|route| route.direction == direction)
        .collect();
    let best = app.best_match(lane.iter().map(|route| &route.app))?;
    Some(lane[best].preset.as_str()).filter(|preset| !preset.is_empty())
}

/// What the store says `app` runs in `direction`, as the engine is to run it: `None` to follow.
fn store_choice(app: &App, direction: DeviceDirection, key: &AppKey) -> Option<String> {
    match app.app_preset(key, direction) {
        AppPreset::Preset(name) => Some(name.to_owned()),
        AppPreset::Follow | AppPreset::Missing(_) => None,
    }
}

fn route_of<'a>(routes: &'a [AppRoute], app: &AppKey, direction: DeviceDirection) -> &'a AppRoute {
    routes
        .iter()
        .find(|route| route.app == *app && route.direction == direction)
        .unwrap_or_else(|| panic!("a {direction:?} route for {app:?} in {routes:?}"))
}

fn output(route: &AppRoute) -> DspParams {
    match route.params {
        RouteParams::Output(params) => params,
        RouteParams::Input(_) => panic!("{route:?} carries a microphone's snapshot"),
    }
}

fn input(route: &AppRoute) -> InputDspParams {
    match route.params {
        RouteParams::Input(params) => params,
        RouteParams::Output(_) => panic!("{route:?} carries the speakers' snapshot"),
    }
}

/// Whether `route`'s snapshot has the power on: the effects run.
fn powered(route: &AppRoute) -> bool {
    match route.params {
        RouteParams::Output(params) => params.power,
        RouteParams::Input(params) => params.power,
    }
}

/// `route` with the power switched `power` in its snapshot.
fn with_power(mut route: AppRoute, power: bool) -> AppRoute {
    match &mut route.params {
        RouteParams::Output(params) => params.power = power,
        RouteParams::Input(params) => params.power = power,
    }
    route
}

/// How many times `text` was raised as a notice among `events`.
fn notices(events: &[AppEvent], text: &str) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, AppEvent::Notice { message } if message == text))
        .count()
}

/// Select `lane`'s preset `name` in the window, leaving the window on `lane`.
fn pick(app: &mut App, lane: DeviceDirection, name: &str) {
    app.handle(&[UiAction::SetEditDirection(lane)]);
    let at = app
        .state
        .presets
        .iter()
        .position(|preset| preset.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"));
    app.handle(&[UiAction::SelectPreset(at)]);
}

/// `Raid`: a user preset of the speakers, saved from `Gaming` with a stronger bass — selected.
fn with_raid(app: &mut App) {
    pick(app, OUT, "Gaming");
    app.handle(&[
        UiAction::SetEffect(Effect::Bass, 9.0),
        UiAction::SavePresetAs("Raid".to_owned()),
    ]);
    assert_eq!(app.lane_preset(OUT), Some(("Raid", false)));
}

// ---- the example ------------------------------------------------------------------------------

#[test]
fn battlefield_brave_and_discord_each_run_their_own_preset_at_the_same_time() {
    let (mut app, engine, _dir) = started();
    for (app_key, direction, preset) in [
        (battlefield(), OUT, "Gaming"),
        (brave(), OUT, "Volume Boost"),
        (discord(), IN, "Headset"),
    ] {
        assert_eq!(
            app.set_app_preset(&app_key, direction, Some(preset)),
            Ok(true)
        );
    }
    // The engine has every rule before anything plays; it builds a route once a stream needs one.
    let routes = the_last_routes_sent(&engine);
    assert_eq!(
        presets_of(&routes),
        [
            (OUT, battlefield(), "Gaming"),
            (OUT, brave(), "Volume Boost"),
            (IN, discord(), "Headset"),
        ]
    );

    play(
        &mut app,
        &engine,
        vec![
            stream(40, OUT, &battlefield()),
            stream(41, OUT, &brave()),
            stream(42, IN, &discord()),
            // Discord plays too; its rule leaves the speakers to follow.
            stream(43, OUT, &discord()),
        ],
    );
    assert!(
        routes_sent(&engine).is_empty(),
        "streams that come change no rule"
    );
    assert_eq!(engine_choice(&routes, OUT, &discord()), None);

    let game = route_of(&routes, &battlefield(), OUT);
    assert_eq!(game.preset, "Gaming");
    assert!(game.chain.is_empty());
    let params = output(game);
    assert!(
        (params.effect(Effect::Bass) - 0.6).abs() < 0.01,
        "{params:?}"
    );
    assert_eq!(params.effect(Effect::DynamicBoost), 0.0);
    let (centres, gains) = params.bands();
    let curve = gaming_curve();
    assert_eq!(
        centres,
        curve.iter().map(|b| b.center_hz).collect::<Vec<_>>()
    );
    assert_eq!(gains, curve.iter().map(|b| b.boost_db).collect::<Vec<_>>());
    // The levels are the speakers', whichever preset runs.
    assert_eq!(params.master_gain_db, 2.0);
    assert_eq!(params.balance, -1.5);
    assert_eq!(params.volume_leveling_db, 1.0);
    assert!(params.power && !params.mute);

    let browser = output(route_of(&routes, &brave(), OUT));
    assert_eq!(
        browser.bands().0.len(),
        10,
        "a five-band preset is fitted onto the user's ten bands"
    );
    assert_eq!(
        browser.effect(Effect::DynamicBoost),
        scale::slider_to_value_for(Effect::DynamicBoost, scale::SLIDER_MAX),
        "Dynamic Boost past the slider's dead top runs at the top, as on the lane"
    );
    assert_eq!(browser.master_gain_db, 2.0);

    let call = route_of(&routes, &discord(), IN);
    assert_eq!(call.preset, "Headset");
    assert_eq!(call.chain, "podcast");
    let voice = input(call);
    assert_eq!(voice.makeup_db, 4.0);
    assert!(voice.power && !voice.mute);

    assert_eq!(app.app_routes(), routes.as_slice());
}

#[test]
fn a_route_runs_exactly_what_its_lane_runs_on_the_same_preset() {
    let (mut app, engine, _dir) = started();
    app.set_noise_suppression(NoiseSuppressionOverride::Strong);
    for (app_key, direction, preset) in [
        (battlefield(), OUT, "Volume Boost"),
        (discord(), IN, "Headset"),
    ] {
        app.set_app_preset(&app_key, direction, Some(preset))
            .expect("a preset of the lane");
    }
    let routes = the_last_routes_sent(&engine);

    pick(&mut app, OUT, "Volume Boost");
    // Everything but the speed modes' Hall, which only the lane runs and no route ever does
    // (item 3.10, design §4.5): the comparison leaves it out.
    assert_eq!(
        output(route_of(&routes, &battlefield(), OUT)),
        DspParams {
            mode_reverb: crossfx_core::ModeReverb::Off,
            ..app.played_params()
        }
    );

    pick(&mut app, IN, "Headset");
    let call = route_of(&routes, &discord(), IN);
    assert_eq!(input(call), *app.input_params());
    assert_eq!(call.chain, app.input_chain());
    assert_eq!(input(call).denoise_level, DenoiseLevel::Strong);
}

#[test]
fn two_applications_on_one_preset_share_its_name_in_the_payload() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    app.set_app_preset(&brave(), OUT, Some("Gaming"))
        .expect("set");
    let routes = the_last_routes_sent(&engine);
    assert_eq!(routes.len(), 2);
    assert!(
        routes.iter().all(|route| route.preset == "Gaming"),
        "{routes:?}"
    );
    assert_eq!(routes[0].params, routes[1].params);
    let apps: Vec<&AppKey> = routes.iter().map(|route| &route.app).collect();
    assert!(apps.contains(&&battlefield()) && apps.contains(&&brave()));
}

// ---- follow -------------------------------------------------------------------------------------

#[test]
fn an_application_that_follows_its_lane_gets_no_route() {
    let (mut app, engine, _dir) = started();
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &battlefield()), stream(2, IN, &discord())],
    );
    assert!(
        routes_sent(&engine).is_empty(),
        "nothing has a preset of its own: the engine hears nothing"
    );
    assert!(app.app_routes().is_empty());

    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    let routes = the_routes_sent(&engine);
    assert_eq!(presets_of(&routes), [(OUT, battlefield(), "Gaming")]);
    assert_eq!(
        engine_choice(&routes, OUT, &discord()),
        None,
        "Discord still follows"
    );
    assert_eq!(
        engine_choice(&routes, IN, &battlefield()),
        None,
        "and nothing records through Gaming"
    );

    // Back to following: the route goes.
    assert_eq!(app.set_app_preset(&battlefield(), OUT, None), Ok(true));
    assert_eq!(the_routes_sent(&engine), Vec::<AppRoute>::new());
}

#[test]
fn a_rule_reaches_the_engine_whether_or_not_its_application_runs_and_its_quitting_changes_nothing()
{
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    let routes = the_routes_sent(&engine);
    assert_eq!(
        presets_of(&routes),
        [(OUT, battlefield(), "Gaming")],
        "the engine builds nothing until the game plays, and then needs no word from the app"
    );

    play(&mut app, &engine, vec![stream(7, OUT, &battlefield())]);
    assert!(routes_sent(&engine).is_empty());

    // It closes its stream between two levels, or quits: the engine keeps the route for a while,
    // and the next stream finds the rule where it was.
    play(&mut app, &engine, Vec::new());
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(app.app_routes(), routes.as_slice());
    play(&mut app, &engine, vec![stream(8, OUT, &battlefield())]);
    assert!(routes_sent(&engine).is_empty());
}

#[test]
fn a_store_with_rules_reaches_the_engine_at_start_up() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\noutput_preset = \"Gaming\"\n\
         last_seen = 1\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
    assert_eq!(
        presets_of(&the_routes_sent(&engine)),
        [(OUT, battlefield(), "Gaming")]
    );
}

#[test]
fn a_rule_is_for_the_lane_it_names_only() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&discord(), IN, Some("Headset"))
        .expect("set");
    let routes = the_routes_sent(&engine);
    assert_eq!(presets_of(&routes), [(IN, discord(), "Headset")]);
    // Discord only plays: its microphone rule has nothing to route.
    play(&mut app, &engine, vec![stream(3, OUT, &discord())]);
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(engine_choice(&routes, OUT, &discord()), None);
}

#[test]
fn an_application_with_many_streams_is_one_rule_and_the_engines_order_is_no_change() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    app.set_app_preset(&brave(), OUT, Some("Volume Boost"))
        .expect("set");
    assert_eq!(the_last_routes_sent(&engine).len(), 2);
    play(
        &mut app,
        &engine,
        vec![
            stream(1, OUT, &battlefield()),
            stream(2, OUT, &battlefield()),
            stream(3, OUT, &brave()),
        ],
    );
    assert!(routes_sent(&engine).is_empty());

    play(
        &mut app,
        &engine,
        vec![stream(3, OUT, &brave()), stream(1, OUT, &battlefield())],
    );
    assert!(
        routes_sent(&engine).is_empty(),
        "the same routes in another order are not news"
    );
}

#[test]
fn a_general_rule_reaches_the_engine_under_its_own_key_and_covers_every_application_it_names() {
    let (mut app, engine, _dir) = started();
    // Written from the command line with only a name.
    let by_name = key("", "Discord", "");
    app.set_app_preset(&by_name, IN, Some("Headset"))
        .expect("set");
    let routes = the_routes_sent(&engine);
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].app, by_name, "the rule's own key");
    assert_eq!(engine_choice(&routes, IN, &discord()), Some("Headset"));
    play(&mut app, &engine, vec![stream(9, IN, &discord())]);
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(
        app.app_rules().apps.len(),
        1,
        "the general rule covers the application: it is not added again"
    );
    assert!(app.app_is_running(&by_name));
}

#[test]
fn forgetting_a_running_application_takes_its_route_away_and_keeps_it_listed() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let _ = routes_sent(&engine);

    assert!(app.forget_app(&battlefield()));
    assert_eq!(the_routes_sent(&engine), Vec::<AppRoute>::new());
    let rule = app
        .app_rules()
        .rule(&battlefield())
        .expect("still remembered");
    assert!(!rule.has_preset(OUT) && !rule.has_preset(IN));
    assert!(app.app_is_running(&battlefield()));

    assert!(!app.forget_app(&brave()), "nothing to forget");
    assert!(!app.app_is_running(&brave()));
}

// ---- a rule that follows beside one that names a preset ----------------------------------------

fn native_firefox() -> AppKey {
    key("firefox", "Firefox", "")
}

fn flatpak_firefox() -> AppKey {
    key("firefox", "Firefox", "org.mozilla.firefox")
}

/// For each of `streams`, on both lanes: the engine, given what the app last sent, runs what the
/// store says.
fn assert_the_engine_runs_what_the_store_says(app: &App, streams: &[AppKey]) {
    for stream in streams {
        for direction in DeviceDirection::ALL {
            assert_eq!(
                engine_choice(app.app_routes(), direction, stream).map(str::to_owned),
                store_choice(app, direction, stream),
                "{stream:?} in {direction:?}, given {:?}",
                app.app_routes()
            );
        }
    }
}

#[test]
fn a_flatpak_that_follows_beside_the_native_rule_on_a_preset_stays_on_its_lane() {
    let (mut app, engine, _dir) = started();
    // The native Firefox plays, and gets Music of its own.
    play(&mut app, &engine, vec![stream(1, OUT, &native_firefox())]);
    app.set_app_preset(&native_firefox(), OUT, Some("Music"))
        .expect("set");
    // The Flatpak one starts: the native rule covers it by the program, so it has no row of its
    // own until the command line gives it a microphone preset, which copies Music along.
    play(
        &mut app,
        &engine,
        vec![
            stream(1, OUT, &native_firefox()),
            stream(2, OUT, &flatpak_firefox()),
            stream(3, IN, &flatpak_firefox()),
        ],
    );
    app.set_named_app_preset("org.mozilla.firefox", IN, Some("Headset"))
        .expect("set");
    assert_eq!(app.app_rules().apps.len(), 2);
    // Then "CrossFX's preset" on its row's output.
    app.set_app_preset(&flatpak_firefox(), OUT, None)
        .expect("set");
    assert_eq!(app.app_preset(&flatpak_firefox(), OUT), AppPreset::Follow);

    let routes = the_last_routes_sent(&engine);
    assert_eq!(
        engine_choice(&routes, OUT, &flatpak_firefox()),
        None,
        "the native rule matches it by the program, but its own rule follows: {routes:?}"
    );
    assert_eq!(
        engine_choice(&routes, OUT, &native_firefox()),
        Some("Music")
    );
    assert_eq!(
        engine_choice(&routes, IN, &flatpak_firefox()),
        Some("Headset")
    );
    assert_eq!(
        engine_choice(&routes, IN, &native_firefox()),
        None,
        "the Flatpak's rule matches the native one by the program too"
    );
    assert_eq!(
        presets_of(&routes),
        [
            (OUT, native_firefox(), "Music"),
            (IN, flatpak_firefox(), "Headset"),
        ]
    );
    assert_eq!(
        routes.len(),
        4,
        "each beside a rule that follows: {routes:?}"
    );
}

#[test]
fn a_program_that_follows_beside_a_rule_for_its_name_on_a_preset_stays_on_its_lane() {
    let (mut app, engine, _dir) = started();
    let by_name = key("", "Game", "");
    let program = key("game.exe", "Game", "");
    app.set_app_preset(&by_name, OUT, Some("Gaming"))
        .expect("set");
    app.set_app_preset(&program, IN, Some("Headset"))
        .expect("a rule of its own, carrying Gaming along");
    app.set_app_preset(&program, OUT, None).expect("set");
    let _ = routes_sent(&engine);
    assert_the_engine_runs_what_the_store_says(
        &app,
        &[
            program.clone(),
            by_name,
            key("", "Game", ""),
            key("GAME.EXE", "", ""),
        ],
    );
    assert_eq!(engine_choice(app.app_routes(), OUT, &program), None);
}

#[test]
fn a_rule_naming_a_preset_that_is_not_there_keeps_its_application_off_the_general_rules_one() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"firefox\"\nname = \"Firefox\"\noutput_preset = \"Music\"\n\
         last_seen = 2\n\n\
         [[app]]\nbinary = \"firefox\"\nname = \"Firefox\"\nflatpak = \"org.mozilla.firefox\"\n\
         output_preset = \"Deleted last week\"\nlast_seen = 1\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
    assert_eq!(
        app.app_preset(&flatpak_firefox(), OUT),
        AppPreset::Missing("Deleted last week")
    );
    assert_eq!(
        engine_choice(app.app_routes(), OUT, &flatpak_firefox()),
        None,
        "it follows the lane, as the window says"
    );
    assert_eq!(
        engine_choice(app.app_routes(), OUT, &native_firefox()),
        Some("Music")
    );
}

#[test]
fn the_engine_runs_for_every_application_what_the_store_says_however_the_rules_overlap() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    // Rules that overlap every way the store matches: by id, by program in two cases and by path,
    // by name alone; some on a preset, some following, one on a preset that is gone.
    std::fs::write(
        &file,
        "[[app]]\nname = \"Discord\"\noutput_preset = \"Music\"\ninput_preset = \"Headset\"\n\
         last_seen = 9\n\n\
         [[app]]\nbinary = \"Discord\"\nname = \"Discord\"\n\
         flatpak = \"com.discordapp.Discord\"\nlast_seen = 8\n\n\
         [[app]]\nbinary = \"/opt/vesktop/VESKTOP\"\nname = \"Discord\"\n\
         input_preset = \"Clean\"\nlast_seen = 7\n\n\
         [[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\n\
         output_preset = \"Gaming\"\nlast_seen = 6\n\n\
         [[app]]\nbinary = \"BF6.EXE\"\nname = \"Battlefield 6 (beta)\"\n\
         output_preset = \"Gone\"\nlast_seen = 5\n\n\
         [[app]]\nbinary = \"mpv\"\nname = \"mpv\"\nlast_seen = 4\n\n\
         [[app]]\nflatpak = \"com.spotify.Client\"\nname = \"Spotify\"\nlast_seen = 3\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
    let mut streams = Vec::new();
    for flatpak in [
        "",
        "com.discordapp.Discord",
        "com.spotify.Client",
        "org.other.App",
    ] {
        for binary in [
            "", "Discord", "discord", "vesktop", "bf6.exe", "mpv", "other",
        ] {
            for name in [
                "",
                "Discord",
                "Battlefield 6",
                "Battlefield 6 (beta)",
                "mpv",
                "Other",
            ] {
                streams.push(key(binary, name, flatpak));
            }
        }
    }
    assert_the_engine_runs_what_the_store_says(&app, &streams);
}

#[test]
fn a_rule_that_follows_reaches_the_engine_only_where_it_could_outrank_one_on_a_preset() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\noutput_preset = \"Gaming\"\n\
         last_seen = 4\n\n\
         [[app]]\nbinary = \"mpv\"\nname = \"mpv\"\nlast_seen = 3\n\n\
         [[app]]\nname = \"Solitaire\"\nlast_seen = 2\n\n\
         [[app]]\nflatpak = \"com.usebottles.bottles\"\nname = \"Bottles\"\nlast_seen = 1\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
    let entries: Vec<(DeviceDirection, &str, &str)> = app
        .app_routes()
        .iter()
        .map(|route| (route.direction, route.app.display(), route.preset.as_str()))
        .collect();
    assert_eq!(
        entries,
        [
            (OUT, "Battlefield 6", "Gaming"),
            // A Flatpak can run the game under its own id, as Bottles runs Windows games; the
            // store gives such a stream to Bottles' rule, so the engine must too. mpv and a rule
            // for the name Solitaire cannot match any stream Battlefield's rule matches more
            // strongly, and nothing is on a preset in the microphone's lane.
            (OUT, "Bottles", ""),
        ]
    );
}

// ---- rules refused ------------------------------------------------------------------------------

#[test]
fn a_preset_the_lane_does_not_have_or_an_application_with_no_name_is_refused() {
    let (mut app, engine, _dir) = started();
    assert_eq!(
        app.set_app_preset(&battlefield(), OUT, Some("Headset")),
        Err(AppRuleRefusal::UnknownPreset {
            direction: OUT,
            name: "Headset".to_owned(),
        }),
        "a voice preset is not the speakers'"
    );
    assert_eq!(
        app.set_app_preset(&AppKey::default(), OUT, Some("Gaming")),
        Err(AppRuleRefusal::NoApplication)
    );
    assert!(app.app_rules().apps.is_empty());
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(
        AppRuleRefusal::UnknownPreset {
            direction: IN,
            name: "Loud".to_owned(),
        }
        .to_string(),
        r#"no input preset is called "Loud""#
    );
}

// ---- presets saved, renamed, deleted ------------------------------------------------------------

#[test]
fn deleting_a_preset_returns_its_applications_to_following_and_says_so_once() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    with_raid(&mut app);
    app.set_app_preset(&battlefield(), OUT, Some("Raid"))
        .expect("set");
    app.set_app_preset(&brave(), OUT, Some("Raid"))
        .expect("set");
    assert_eq!(the_last_routes_sent(&engine).len(), 2);
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &battlefield()), stream(2, OUT, &brave())],
    );
    let _ = app.drain_events();

    app.handle(&[UiAction::DeletePreset]);
    assert_eq!(the_routes_sent(&engine), Vec::<AppRoute>::new());
    for app_key in [battlefield(), brave()] {
        assert_eq!(app.app_preset(&app_key, OUT), AppPreset::Follow);
    }
    let said = followed_notice("Raid");
    assert_eq!(notices(&app.drain_events(), &said), 1);
    assert_eq!(app.state.notification.as_deref(), Some(said.as_str()));
    // Written at once: the next start follows too.
    let saved = AppRules::load_from(&file);
    assert!(
        saved.apps.iter().all(|rule| !rule.has_preset(OUT)),
        "{saved:?}"
    );

    // The applications keep playing: nothing is said again.
    play(
        &mut app,
        &engine,
        vec![stream(2, OUT, &brave()), stream(1, OUT, &battlefield())],
    );
    assert_eq!(notices(&app.drain_events(), &said), 0);
}

#[test]
fn deleting_a_preset_no_rule_names_says_nothing_about_applications() {
    let (mut app, engine, _dir) = started();
    with_raid(&mut app);
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let _ = routes_sent(&engine);
    let _ = app.drain_events();

    app.handle(&[UiAction::DeletePreset]);
    assert!(routes_sent(&engine).is_empty(), "Gaming still runs");
    assert_eq!(notices(&app.drain_events(), &followed_notice("Raid")), 0);
    assert_eq!(
        app.app_preset(&battlefield(), OUT),
        AppPreset::Preset("Gaming")
    );
}

#[test]
fn deleting_a_user_copy_of_a_factory_preset_leaves_the_rule_on_the_factory_one() {
    let (mut app, engine, _dir) = started();
    // A user preset called `Gaming` shadows the factory one of that name.
    pick(&mut app, OUT, "Music");
    app.handle(&[
        UiAction::SetEffect(Effect::Bass, 10.0),
        UiAction::SavePresetAs("Gaming".to_owned()),
    ]);
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let mine = output(&the_routes_sent(&engine)[0]);
    assert_eq!(mine.effect(Effect::Bass), 1.0);
    let _ = app.drain_events();

    pick(&mut app, OUT, "Gaming");
    app.handle(&[UiAction::DeletePreset]);
    let routes = the_routes_sent(&engine);
    assert_eq!(
        routes[0].preset, "Gaming",
        "the factory Gaming takes its place"
    );
    assert!((output(&routes[0]).effect(Effect::Bass) - 0.6).abs() < 0.01);
    assert_eq!(notices(&app.drain_events(), &followed_notice("Gaming")), 0);
}

#[test]
fn a_renamed_preset_carries_its_applications_to_its_new_name() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    with_raid(&mut app);
    app.set_app_preset(&battlefield(), OUT, Some("Raid"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let before = the_routes_sent(&engine);

    app.rename_preset("Raid Night");
    let after = the_routes_sent(&engine);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].preset, "Raid Night");
    assert_eq!(
        after[0].params, before[0].params,
        "the same preset, renamed"
    );
    assert_eq!(
        app.app_preset(&battlefield(), OUT),
        AppPreset::Preset("Raid Night")
    );
    assert_eq!(
        AppRules::load_from(&file).preset_for(&battlefield(), OUT),
        Some("Raid Night")
    );
}

#[test]
fn saving_over_a_preset_an_application_runs_sends_what_was_saved_and_never_the_unsaved_edits() {
    let (mut app, engine, _dir) = started();
    with_raid(&mut app);
    app.set_app_preset(&battlefield(), OUT, Some("Raid"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let saved = output(&the_routes_sent(&engine)[0]);
    assert!((saved.effect(Effect::Bass) - 0.9).abs() < 0.01, "{saved:?}");

    app.handle(&[UiAction::SetEffect(Effect::Bass, 2.0)]);
    assert_eq!(app.lane_preset(OUT), Some(("Raid", true)));
    assert!(
        routes_sent(&engine).is_empty(),
        "an edit the window has not saved is the lane's alone"
    );

    app.handle(&[UiAction::SavePreset]);
    let routes = the_routes_sent(&engine);
    assert!((output(&routes[0]).effect(Effect::Bass) - 0.2).abs() < 0.01);
}

#[test]
fn a_rule_naming_a_preset_that_is_not_there_follows_says_so_once_and_comes_back_with_it() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\noutput_preset = \"Nowhere\"\n\
         last_seen = 1\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
    assert_eq!(
        app.app_preset(&battlefield(), OUT),
        AppPreset::Missing("Nowhere")
    );

    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert!(routes_sent(&engine).is_empty(), "it follows the lane");
    let said = followed_notice("Nowhere");
    assert_eq!(notices(&app.drain_events(), &said), 1);
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &battlefield()), stream(2, OUT, &brave())],
    );
    assert_eq!(notices(&app.drain_events(), &said), 0, "once a session");
    assert_eq!(
        app.app_rules().preset_for(&battlefield(), OUT),
        Some("Nowhere"),
        "the rule is not rewritten"
    );

    // A preset of that name appears: the application runs it.
    pick(&mut app, OUT, "Gaming");
    app.handle(&[UiAction::SavePresetAs("Nowhere".to_owned())]);
    let routes = the_routes_sent(&engine);
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].preset, "Nowhere");
}

// ---- what every chain shares --------------------------------------------------------------------

/// Battlefield on `Gaming` and Discord on `Headset`, both running, what that sent taken.
fn routed() -> (App, FakeEngine, tempfile::TempDir) {
    let (mut app, engine, dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    app.set_app_preset(&discord(), IN, Some("Headset"))
        .expect("set");
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &battlefield()), stream(2, IN, &discord())],
    );
    let _ = routes_sent(&engine);
    (app, engine, dir)
}

#[test]
fn no_playback_route_ever_carries_the_hall() {
    // Item 3.10, design §4.5 (fix V-4, R-2): the Slowed + Reverb Hall sounds only on the output
    // lane. Every music preset a route can run carries `Off`, and so do the routes the power
    // switch turns off before it takes them away — with the Hall engaged on the lane itself, so
    // that a route built from the lane's own snapshot would carry it and fail here.
    let (mut app, engine, _dir) = routed();
    let hall = crossfx_core::ModeReverb::Hall { strength: 70 };
    app.params.mode_reverb = hall;
    for preset in ["Music", "Gaming", "Volume Boost"] {
        app.set_app_preset(&battlefield(), OUT, Some(preset))
            .expect("a preset of the lane");
        let routes = the_last_routes_sent(&engine);
        assert_eq!(
            output(route_of(&routes, &battlefield(), OUT)).mode_reverb,
            crossfx_core::ModeReverb::Off,
            "{preset}"
        );
    }
    assert_eq!(app.params.mode_reverb, hall, "the lane kept its Hall");
    app.handle(&[UiAction::TogglePower]);
    let mut seen = 0;
    for routes in routes_sent(&engine) {
        for route in routes.iter().filter(|route| route.direction == OUT) {
            assert_eq!(output(route).mode_reverb, crossfx_core::ModeReverb::Off);
            seen += 1;
        }
    }
    assert!(
        seen > 0,
        "the power switch sent no playback route to look at"
    );
    assert_eq!(app.params.mode_reverb, hall, "the lane kept its Hall");
}

#[test]
fn moving_a_level_the_speakers_share_resends_the_playback_routes_with_it() {
    let (mut app, engine, _dir) = routed();
    let game = |routes: &[AppRoute]| output(route_of(routes, &battlefield(), OUT));

    app.handle(&[UiAction::SetMasterGain(6.0)]);
    let routes = the_routes_sent(&engine);
    assert_eq!(game(&routes).master_gain_db, 6.0);
    assert_eq!(
        input(route_of(&routes, &discord(), IN)).makeup_db,
        4.0,
        "a recording route keeps its voice's own makeup"
    );

    app.handle(&[UiAction::SetBalance(3.0)]);
    assert_eq!(game(&the_routes_sent(&engine)).balance, 3.0);
    app.handle(&[UiAction::SetVolumeLeveling(2.5)]);
    assert_eq!(game(&the_routes_sent(&engine)).volume_leveling_db, 2.5);
    app.handle(&[UiAction::SetFilterQ(2.0)]);
    assert_eq!(game(&the_routes_sent(&engine)).filter_q, 2.0);

    app.handle(&[UiAction::SetBandCount(15)]);
    let bands = game(&the_routes_sent(&engine));
    assert_eq!(bands.bands().0.len(), 15, "the user's band count");

    // Nothing moved: nothing is sent.
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    assert!(routes_sent(&engine).is_empty());
}

#[test]
fn interface_and_sound_resends_the_playback_routes_on_the_windows_dsp_and_leaves_the_voices_alone()
{
    // «Like the original FxSound LLC» = Interface and sound plays the original's DSP on the
    // output lane and on every application's output route; the voice chain has no counterpart in
    // the original, so a recording route's snapshot does not move.
    use crossfx_core::{DspCompat, WindowsParity};
    let (mut app, engine, _dir) = routed();
    let game = |routes: &[AppRoute]| output(route_of(routes, &battlefield(), OUT));
    let voice = |routes: &[AppRoute]| input(route_of(routes, &discord(), IN));
    let before = app.app_routes().to_vec();
    assert_eq!(game(&before).compat, DspCompat::Linux);

    // Interface alone changes no sound: no route is sent.
    assert_eq!(
        app.set_windows_parity(WindowsParity::Interface, false),
        Ok(())
    );
    assert!(
        routes_sent(&engine).is_empty(),
        "Interface plays CrossFX's DSP"
    );

    assert_eq!(app.set_windows_parity(WindowsParity::Sound, false), Ok(()));
    let windows = the_routes_sent(&engine);
    assert_eq!(game(&windows).compat, DspCompat::Windows);
    assert_eq!(
        game(&windows),
        DspParams {
            compat: DspCompat::Windows,
            ..game(&before)
        },
        "only whose DSP it is changes"
    );
    assert_eq!(
        voice(&windows),
        voice(&before),
        "the voice route is untouched"
    );

    assert_eq!(app.set_windows_parity(WindowsParity::Off, false), Ok(()));
    let linux = the_routes_sent(&engine);
    assert_eq!(game(&linux).compat, DspCompat::Linux);
    assert_eq!(game(&linux), game(&before), "back to what it was");
    assert_eq!(
        voice(&linux),
        voice(&before),
        "the voice route is untouched"
    );
}

#[test]
fn a_voices_own_makeup_and_the_edit_direction_move_no_route() {
    let (mut app, engine, _dir) = routed();
    app.handle(&[UiAction::SetEditDirection(IN)]);
    app.handle(&[UiAction::SetMasterGain(9.0)]);
    app.handle(&[UiAction::SetEditDirection(OUT)]);
    assert!(routes_sent(&engine).is_empty());
}

#[test]
fn a_microphone_setting_reaches_the_recording_routes() {
    let (mut app, engine, _dir) = routed();
    app.set_noise_suppression(NoiseSuppressionOverride::Strong);
    let routes = the_routes_sent(&engine);
    let voice = input(route_of(&routes, &discord(), IN));
    assert_eq!(voice.denoise_level, DenoiseLevel::Strong);
    assert!(voice.rnnoise, "a pinned level runs the denoiser");
}

#[test]
fn turning_the_power_off_takes_every_route_away_and_turning_it_on_brings_them_back() {
    // Power off hands both defaults back so that nothing passes through CrossFX (U12): a game
    // left on `CrossFX (Output) · Gaming` would stay on the lane's device, at CrossFX's volume,
    // when the user moves the system's default somewhere else.
    let (mut app, engine, _dir) = routed();
    let before = app.app_routes().to_vec();
    assert!(!before.is_empty());

    app.handle(&[UiAction::TogglePower]);
    assert_eq!(
        the_last_routes_sent(&engine),
        [],
        "no route while the power is off"
    );
    assert!(app.app_routes().is_empty());
    assert_eq!(
        store_choice(&app, OUT, &battlefield()).as_deref(),
        Some("Gaming"),
        "the choice itself is kept"
    );

    // Nothing that changes meanwhile puts a route back: a level, a preset saved, a new rule.
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    app.set_app_preset(&brave(), OUT, Some("Volume Boost"))
        .expect("set");
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &battlefield()), stream(3, OUT, &brave())],
    );
    assert!(routes_sent(&engine).iter().all(Vec::is_empty));
    assert!(app.app_routes().is_empty());

    app.handle(&[UiAction::TogglePower]);
    let routes = the_routes_sent(&engine);
    assert_eq!(
        presets_of(&routes),
        [
            (OUT, battlefield(), "Gaming"),
            (OUT, brave(), "Volume Boost"),
            (IN, discord(), "Headset")
        ],
        "every rule resolved meanwhile, back at once"
    );
    let game = output(route_of(&routes, &battlefield(), OUT));
    assert!(game.power);
    assert_eq!(game.master_gain_db, 6.0, "with the levels of the moment");
    assert!(input(route_of(&routes, &discord(), IN)).power);
}

#[test]
fn turning_the_power_off_switches_every_route_off_before_it_takes_them_away() {
    // The engine keeps a route no rule names any more for as long as a stream it cannot move is
    // on it — one pinned to the route's node, or anchored there by WirePlumber — running what it
    // was last sent. Taken away at once, such a route went on with the preset's effects while the
    // switch said `Off`.
    let (mut app, engine, _dir) = routed();
    let before = app.app_routes().to_vec();
    assert!(
        before
            .iter()
            .filter(|route| !route.preset.is_empty())
            .all(powered),
        "{before:?}"
    );

    app.handle(&[UiAction::TogglePower]);
    let sent = routes_sent(&engine);
    let [bypassed, none] = sent.as_slice() else {
        panic!("the routes switched off, then none: {sent:?}");
    };
    assert!(
        !bypassed.iter().any(powered),
        "no route is left running its effects: {bypassed:?}"
    );
    assert_eq!(
        bypassed
            .iter()
            .cloned()
            .map(|route| with_power(route, true))
            .collect::<Vec<_>>(),
        before,
        "the routes as they were, with nothing but the power changed"
    );
    assert!(none.is_empty());

    // Off stays off: nothing more is sent, and nothing that is sent runs.
    app.handle(&[UiAction::SetMasterGain(6.0)]);
    assert!(routes_sent(&engine).is_empty());
}

#[test]
fn a_start_with_the_power_off_sends_no_route_until_it_is_turned_on() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let file = dir.path().join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\noutput_preset = \"Gaming\"\n\
         last_seen = 1\n",
    )
    .expect("write the store");
    let settings = Settings {
        output_preset: "Music".to_owned(),
        power: false,
        ..Settings::default()
    };
    let engine = FakeEngine::new();
    let mut app = App::start_for_tests(
        settings,
        music_presets(dir.path()),
        voice_presets(dir.path()),
        &engine,
    );
    app.use_app_rules_file_for_tests(file);
    assert_eq!(
        store_choice(&app, OUT, &battlefield()).as_deref(),
        Some("Gaming")
    );
    assert!(
        routes_sent(&engine).iter().all(Vec::is_empty),
        "a game started while CrossFX is off is moved nowhere"
    );

    app.handle(&[UiAction::TogglePower]);
    assert_eq!(
        presets_of(&the_last_routes_sent(&engine)),
        [(OUT, battlefield(), "Gaming")]
    );
}

#[test]
fn a_system_going_to_sleep_leaves_every_route_to_the_engine_s_own_mute() {
    // The engine silences each route with its lane while the system sleeps, and gives a sleep
    // that never ends up after a minute awake. A route that carried the app's own mute would stay
    // silent for as long as logind's `false` stayed lost.
    let (mut app, engine, _dir) = routed();
    app.system_sleeping(true);
    assert!(
        routes_sent(&engine).is_empty(),
        "nothing to change on a route"
    );
    assert!(app.app_routes().iter().all(|route| match route.params {
        RouteParams::Output(params) => !params.mute,
        RouteParams::Input(params) => !params.mute,
    }));
}

// ---- the store ----------------------------------------------------------------------------------

#[test]
fn an_application_seen_for_the_first_time_is_remembered_following_both_lanes_at_once() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);

    let rule = app.app_rules().rule(&battlefield()).expect("remembered");
    assert_eq!(rule.key, battlefield());
    assert!(!rule.has_preset(OUT) && !rule.has_preset(IN));
    assert!(rule.last_seen > 0);
    assert_eq!(
        AppRules::load_from(&file).apps,
        app.app_rules().apps,
        "written at once"
    );
    assert_eq!(app.running_apps(OUT), vec![&battlefield()]);
    assert!(app.running_apps(IN).is_empty());
}

#[test]
fn an_application_seen_again_is_written_a_while_later_or_on_the_way_out() {
    let (mut app, engine, dir) = started();
    let file = dir.path().join("apps.toml");
    let remembered = "[[app]]\nbinary = \"bf6.exe\"\nname = \"Battlefield 6\"\nlast_seen = 1\n";
    std::fs::write(&file, remembered).expect("write the store");
    app.use_app_rules_file_for_tests(file.clone());

    let before = Instant::now();
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let seen = app.app_rules().apps[0].last_seen;
    assert!(seen > 1, "seen now, in memory");
    assert_eq!(
        AppRules::load_from(&file).apps[0].last_seen,
        1,
        "not written on every report"
    );
    let due = app.next_deadline().expect("the store is due to be written");
    assert!(due >= before + SEEN_SAVE_DELAY, "{due:?}");

    app.poll_audio_at(due - Duration::from_secs(1));
    assert_eq!(AppRules::load_from(&file).apps[0].last_seen, 1);
    app.poll_audio_at(due);
    assert_eq!(AppRules::load_from(&file).apps[0].last_seen, seen);
    assert_eq!(app.next_deadline(), None);

    // Seen again, and the app quits before the delay is up: written on the way out.
    std::fs::write(&file, remembered).expect("write the store");
    app.use_app_rules_file_for_tests(file.clone());
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    app.shutdown();
    assert!(AppRules::load_from(&file).apps[0].last_seen > 1);
}

#[test]
fn a_rule_chosen_is_written_at_once() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    app.set_app_preset(&discord(), IN, Some("Headset"))
        .expect("set");
    assert_eq!(
        AppRules::load_from(&file).preset_for(&discord(), IN),
        Some("Headset")
    );
    assert_eq!(app.next_deadline(), None, "nothing left to write");
}

#[test]
fn a_test_app_keeps_its_store_in_memory() {
    let (mut app, engine, _dir) = started();
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert!(app.apps.path.is_none());
    assert_eq!(app.app_rules().apps.len(), 1);
}

#[test]
fn a_choice_the_disk_would_not_take_is_written_on_the_way_out_with_nothing_playing() {
    let (mut app, _engine, dir) = started();
    // The configuration directory cannot be made for a moment: a file is where it would go.
    let config = dir.path().join("config");
    std::fs::write(&config, "in the way").expect("a file");
    let file = config.join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());

    let before = Instant::now();
    assert_eq!(
        app.set_app_preset(&battlefield(), OUT, Some("Gaming")),
        Ok(true),
        "in force for this run whether or not it is written"
    );
    assert!(!file.exists());
    let due = app.next_deadline().expect("the store is still due");
    assert!(due >= before + SAVE_RETRY_DELAY, "{due:?}");

    // The trouble clears; the game has quit and nothing plays; CrossFX exits.
    std::fs::remove_file(&config).expect("out of the way");
    app.shutdown();
    assert_eq!(
        AppRules::load_from(&file).preset_for(&battlefield(), OUT),
        Some("Gaming")
    );
}

#[test]
fn a_write_that_failed_is_tried_again_by_the_timer_until_it_succeeds() {
    let (mut app, _engine, dir) = started();
    let config = dir.path().join("config");
    std::fs::write(&config, "in the way").expect("a file");
    let file = config.join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    app.set_app_preset(&discord(), IN, Some("Headset"))
        .expect("set");

    let due = app.next_deadline().expect("due again");
    app.poll_audio_at(due);
    assert!(!file.exists());
    let again = app.next_deadline().expect("still due while it fails");

    std::fs::remove_file(&config).expect("out of the way");
    app.poll_audio_at(again);
    assert_eq!(
        AppRules::load_from(&file).preset_for(&discord(), IN),
        Some("Headset")
    );
    assert_eq!(app.next_deadline(), None, "nothing left to write");
}

// ---- a name nothing answers to ------------------------------------------------------------------

#[test]
fn a_name_nothing_answers_to_is_kept_as_the_identifier_it_looks_like() {
    let program = |text: &str| key(text, "", "");
    let flatpak = |text: &str| key("", "", text);
    let name = |text: &str| key("", text, "");
    for (text, kept) in [
        ("bf6.exe", program("bf6.exe")),
        ("My Game.EXE", program("My Game.EXE")),
        ("C:\\Games\\bf6.exe", program("C:\\Games\\bf6.exe")),
        ("/usr/bin/mpv", program("/usr/bin/mpv")),
        ("firefox", program("firefox")),
        ("Discord", program("Discord")),
        ("libfoo.so", program("libfoo.so")),
        ("1.2.3", program("1.2.3")),
        ("org..firefox", program("org..firefox")),
        ("com.discordapp.Discord", flatpak("com.discordapp.Discord")),
        (" org.mozilla.firefox ", flatpak("org.mozilla.firefox")),
        (
            "io.github.some_app.Tool-2",
            flatpak("io.github.some_app.Tool-2"),
        ),
        ("Battlefield 6", name("Battlefield 6")),
        ("OBS Studio", name("OBS Studio")),
    ] {
        assert_eq!(unseen_key(text), kept, "{text:?}");
    }
    assert_eq!(
        unseen_description(&flatpak("com.discordapp.Discord")),
        "the Flatpak \"com.discordapp.Discord\""
    );
    assert_eq!(
        unseen_description(&program("bf6.exe")),
        "the program \"bf6.exe\""
    );
    assert_eq!(
        unseen_description(&name("Battlefield 6")),
        "the application called \"Battlefield 6\""
    );
}

#[test]
fn a_flatpak_id_or_a_name_given_before_the_application_ever_ran_reaches_it_when_it_does() {
    let (mut app, engine, _dir) = started();
    for (text, direction, preset) in [
        ("com.discordapp.Discord", IN, "Headset"),
        ("Battlefield 6", OUT, "Gaming"),
    ] {
        let done = app
            .set_named_app_preset(text, direction, Some(preset))
            .expect("kept");
        assert!(done.unseen && !done.held && done.changed, "{done:?}");
    }
    play(
        &mut app,
        &engine,
        vec![stream(1, IN, &discord()), stream(2, OUT, &battlefield())],
    );
    assert_eq!(
        app.app_rules().apps.len(),
        2,
        "each is the application of its rule: {:?}",
        app.app_rules()
    );
    let routes = app.app_routes();
    assert_eq!(engine_choice(routes, IN, &discord()), Some("Headset"));
    assert_eq!(engine_choice(routes, OUT, &battlefield()), Some("Gaming"));
}

#[test]
fn a_cold_start_holds_a_name_it_does_not_know_until_it_hears_what_plays() {
    let (mut app, engine, _dir) = started();
    app.hold_app_presets();
    // Firefox plays as `firefox-bin`, and has never been seen: its name is not its program.
    let firefox = key("firefox-bin", "Firefox", "");
    let done = app
        .set_named_app_preset("Firefox", OUT, Some("Music"))
        .expect("held");
    assert!(done.held && done.unseen && !done.changed, "{done:?}");
    assert!(app.app_rules().apps.is_empty());
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(
        app.set_named_app_preset("Firefox", OUT, Some("Nope")),
        Err(AppRuleRefusal::UnknownPreset {
            direction: OUT,
            name: "Nope".to_owned(),
        }),
        "a preset the lane does not have is refused at once, not held"
    );

    // The engine's first report: the choice is made for the application that answers.
    play(&mut app, &engine, vec![stream(1, OUT, &firefox)]);
    assert_eq!(app.app_rules().apps.len(), 1);
    assert_eq!(app.app_rules().preset_for(&firefox, OUT), Some("Music"));
    assert_eq!(
        engine_choice(app.app_routes(), OUT, &firefox),
        Some("Music")
    );

    // The wait is over: the next name is kept at once.
    let done = app
        .set_named_app_preset("OBS Studio", IN, Some("Clean"))
        .expect("kept");
    assert!(!done.held && done.changed);
}

#[test]
fn a_cold_start_with_nothing_playing_stops_waiting_after_a_while() {
    let (mut app, engine, _dir) = started();
    let before = Instant::now();
    app.hold_app_presets();
    app.set_named_app_preset("com.discordapp.Discord", IN, Some("Headset"))
        .expect("held");
    let until = app.next_deadline().expect("a wait with an end");
    assert!(until >= before + STREAMS_PATIENCE, "{until:?}");

    app.poll_audio_at(until - Duration::from_millis(1));
    assert!(app.app_rules().apps.is_empty(), "still waiting");
    app.poll_audio_at(until);
    assert_eq!(
        app.app_rules()
            .preset_for(&key("", "", "com.discordapp.Discord"), IN),
        Some("Headset"),
        "kept as the Flatpak it names"
    );
    assert_eq!(app.next_deadline(), None);

    // Discord starts later: its rule was waiting for it.
    play(&mut app, &engine, vec![stream(4, IN, &discord())]);
    assert_eq!(app.app_rules().apps.len(), 1);
    assert_eq!(
        engine_choice(app.app_routes(), IN, &discord()),
        Some("Headset")
    );
}

#[test]
fn what_a_cold_start_held_is_kept_on_the_way_out() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    app.hold_app_presets();
    app.set_named_app_preset("bf6.exe", OUT, Some("Gaming"))
        .expect("held");
    app.shutdown();
    assert_eq!(
        AppRules::load_from(&file).preset_for(&battlefield(), OUT),
        Some("Gaming")
    );
}

#[test]
fn to_follow_the_lane_named_after_a_held_choice_is_the_last_word_when_the_wait_ends() {
    let (mut app, _engine, _dir) = started();
    app.hold_app_presets();
    let held = app
        .set_named_app_preset("bf6.exe", OUT, Some("Gaming"))
        .expect("held");
    assert!(held.held && !held.changed, "{held:?}");
    // The user takes it back before CrossFX has heard what plays: nothing is chosen for now.
    let done = app
        .set_named_app_preset("bf6.exe", OUT, None)
        .expect("accepted");
    assert!(
        !done.held && !done.changed && done.apps.is_empty(),
        "{done:?}"
    );
    assert!(app.app_rules().apps.is_empty());

    let until = app.next_deadline().expect("a wait with an end");
    app.poll_audio_at(until);
    assert_eq!(
        app.app_rules().preset_for(&battlefield(), OUT),
        None,
        "the earlier choice must not outlive the later one: {:?}",
        app.app_rules()
    );
    assert_eq!(store_choice(&app, OUT, &battlefield()), None);
}

#[test]
fn to_follow_the_lane_named_after_a_held_choice_reaches_the_application_that_answers() {
    let (mut app, engine, _dir) = started();
    app.hold_app_presets();
    let firefox = key("firefox-bin", "Firefox", "");
    for preset in [Some("Music"), None] {
        app.set_named_app_preset("Firefox", OUT, preset)
            .expect("held or accepted");
    }

    play(&mut app, &engine, vec![stream(1, OUT, &firefox)]);
    assert_eq!(store_choice(&app, OUT, &firefox), None);
    assert_eq!(engine_choice(app.app_routes(), OUT, &firefox), None);
}

#[test]
fn held_choices_are_made_in_the_order_they_were_named() {
    let (mut app, _engine, dir) = started();
    let file = dir.path().join("apps.toml");
    app.use_app_rules_file_for_tests(file.clone());
    app.hold_app_presets();
    // Nothing is held yet, so there is nothing for the first to take back; the last word on the
    // output lane is the last one named there, and the other lane is not touched.
    for (direction, preset) in [
        (OUT, None),
        (OUT, Some("Gaming")),
        (OUT, None),
        (OUT, Some("Music")),
        (IN, None),
    ] {
        app.set_named_app_preset("bf6.exe", direction, preset)
            .expect("held or accepted");
    }
    app.shutdown();
    let kept = AppRules::load_from(&file);
    assert_eq!(kept.preset_for(&battlefield(), OUT), Some("Music"));
    assert_eq!(kept.preset_for(&battlefield(), IN), None);
}

#[test]
fn a_held_choice_that_a_later_one_for_the_same_name_replaces_is_dropped_not_made_and_taken_back() {
    let (mut app, engine, _dir) = started();
    app.hold_app_presets();
    // Withdrawn before CrossFX has heard what plays: no rule for it, as if it was never named.
    for preset in [Some("Gaming"), None] {
        app.set_named_app_preset("ghost.exe", OUT, preset)
            .expect("held or accepted");
    }
    // Replaced: only the last of the two is ever made.
    for preset in [Some("Gaming"), Some("Music")] {
        app.set_named_app_preset("bf6.exe", OUT, preset)
            .expect("held");
    }

    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert_eq!(app.app_rules().apps.len(), 1, "{:?}", app.app_rules());
    assert_eq!(
        app.app_rules().preset_for(&battlefield(), OUT),
        Some("Music")
    );
    for routes in routes_sent(&engine) {
        assert!(
            presets_of(&routes)
                .iter()
                .all(|(_, _, preset)| *preset != "Gaming"),
            "the superseded choice reached the engine: {routes:?}"
        );
    }
}

#[test]
fn a_held_choice_is_dropped_by_a_later_one_that_names_the_program_in_another_case_or_by_its_path() {
    let (mut app, _engine, _dir) = started();
    app.hold_app_presets();
    // The same game in two cases: the last word, to follow the lane, takes back the first, so no
    // rule is made for it and then emptied.
    for (text, preset) in [("BF6.EXE", Some("Gaming")), ("bf6.exe", None)] {
        app.set_named_app_preset(text, OUT, preset)
            .expect("held or accepted");
    }
    // The same program named once by its path and once by its bare name, to follow the lane: the
    // last word takes the first back, so no rule is made for it and then emptied. (Dropping only
    // a held choice with the same text in any case would leave the first to be made, and its rule
    // behind, empty.)
    for (text, preset) in [
        ("C:\\Games\\other2.exe", Some("Gaming")),
        ("other2.exe", None),
    ] {
        app.set_named_app_preset(text, OUT, preset)
            .expect("held or accepted");
    }
    // Replaced by the same program's path in another case: the last word is what is made. This
    // comes out the same with or without the drop; it only guards the order, and the pairs above
    // are what tell the drop from its absence.
    for (text, preset) in [
        ("ghost.exe", Some("Gaming")),
        ("C:\\Games\\GHOST.exe", Some("Volume Boost")),
    ] {
        app.set_named_app_preset(text, OUT, preset).expect("held");
    }
    // Another program in the same folder, and the same name in the other lane, are not it.
    app.set_named_app_preset("C:\\Games\\other.exe", OUT, Some("Music"))
        .expect("held");
    app.set_named_app_preset("ghost.exe", IN, Some("Clean"))
        .expect("held");

    // Nothing plays before the wait ends, so only what was kept is made then.
    let until = app.next_deadline().expect("a wait with an end");
    app.poll_audio_at(until);
    let ghost = key("ghost.exe", "", "");
    assert_eq!(
        app.app_rules().preset_for(&ghost, OUT),
        Some("Volume Boost")
    );
    assert_eq!(app.app_rules().preset_for(&ghost, IN), Some("Clean"));
    assert_eq!(
        app.app_rules().preset_for(&key("other.exe", "", ""), OUT),
        Some("Music")
    );
    // A rule made from a path keeps the whole path as its program, so it is its end that is read.
    for gone in ["bf6.exe", "other2.exe"] {
        assert!(
            app.app_rules()
                .apps
                .iter()
                .all(|rule| !rule.key.binary.to_lowercase().ends_with(gone)),
            "no empty rule for {gone}: {:?}",
            app.app_rules()
        );
    }
}

#[test]
fn a_held_choice_is_dropped_by_a_later_one_for_a_name_that_has_a_rule_by_then() {
    let (mut app, _engine, dir) = started();
    app.use_app_rules_file_for_tests(dir.path().join("apps.toml"));
    app.hold_app_presets();
    app.set_named_app_preset("bf6.exe", OUT, Some("Gaming"))
        .expect("held");
    // A rule for the game appears while CrossFX still waits, and the user now asks for another
    // preset by the same name: the held Gaming must not come after it and replace it.
    app.set_app_preset(&battlefield(), OUT, Some("Music"))
        .expect("rule");
    let done = app
        .set_named_app_preset("bf6.exe", OUT, Some("Music"))
        .expect("accepted");
    assert!(!done.held && !done.unseen, "{done:?}");

    let until = app.next_deadline().expect("a wait with an end");
    app.poll_audio_at(until);
    assert_eq!(
        app.app_rules().preset_for(&battlefield(), OUT),
        Some("Music"),
        "{:?}",
        app.app_rules()
    );
}

// ---- the event stream ---------------------------------------------------------------------------

fn routed_events(events: &[AppEvent]) -> Vec<(AppKey, DeviceDirection, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            AppEvent::AppRouted {
                app,
                direction,
                preset,
            } => Some((app.clone(), *direction, preset.clone())),
            _ => None,
        })
        .collect()
}

fn on_route(id: u32, direction: DeviceDirection, app: &AppKey, preset: &str) -> AppStream {
    AppStream {
        route: Some(preset.to_owned()),
        ..stream(id, direction, app)
    }
}

#[test]
fn where_the_engine_moved_an_application_is_said_once_and_its_return_too() {
    // Linux's per-route report; on Windows the engine sends AppInForce instead.
    if !crossfx_core::PLATFORM.app_presets_at_once {
        return;
    }
    let (mut app, engine, _dir) = started();
    play(
        &mut app,
        &engine,
        vec![
            on_route(1, OUT, &battlefield(), "Gaming"),
            on_route(2, OUT, &battlefield(), "Gaming"),
            stream(3, OUT, &brave()),
        ],
    );
    assert_eq!(
        routed_events(&app.drain_events()),
        [(battlefield(), OUT, Some("Gaming".to_owned()))]
    );

    // The same again, and Discord on its lane: nothing to say.
    play(
        &mut app,
        &engine,
        vec![
            on_route(1, OUT, &battlefield(), "Gaming"),
            stream(4, IN, &discord()),
        ],
    );
    assert!(routed_events(&app.drain_events()).is_empty());

    // Discord is moved, Battlefield back onto its lane.
    play(
        &mut app,
        &engine,
        vec![
            stream(1, OUT, &battlefield()),
            on_route(4, IN, &discord(), "Headset"),
        ],
    );
    assert_eq!(
        routed_events(&app.drain_events()),
        [
            (discord(), IN, Some("Headset".to_owned())),
            (battlefield(), OUT, None),
        ]
    );

    // Discord quits while routed.
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert_eq!(routed_events(&app.drain_events()), [(discord(), IN, None)]);
}

#[test]
fn a_rule_the_engine_has_not_acted_on_is_not_said_to_be_routed() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert_eq!(the_routes_sent(&engine).len(), 1);
    assert!(
        routed_events(&app.drain_events()).is_empty(),
        "the engine's report says where it is, and it has not moved it yet"
    );
    assert!(app.unsaid_changes().is_empty());
}

// ---- Settings ▸ Applications ----------------------------------------------------------------------

use crossfx_ui::dialogs::settings::SettingsAction;
use crossfx_ui::state::RoutedApp;

/// OBS Studio: records, and never plays.
fn obs() -> AppKey {
    key("obs", "OBS Studio", "")
}

/// A pane row as `(name, running, [(lane, preset)])`.
type PaneRow = (String, bool, Vec<(DeviceDirection, Option<String>)>);

/// The pane's rows.
fn pane_rows(app: &App) -> Vec<PaneRow> {
    app.app_rows()
        .into_iter()
        .map(|row| {
            (
                row.name,
                row.running,
                row.lanes
                    .into_iter()
                    .map(|lane| (lane.direction, lane.preset))
                    .collect(),
            )
        })
        .collect()
}

fn row(name: &str, running: bool, lanes: &[(DeviceDirection, Option<&str>)]) -> PaneRow {
    (
        name.to_owned(),
        running,
        lanes
            .iter()
            .map(|(lane, preset)| (*lane, preset.map(str::to_owned)))
            .collect(),
    )
}

/// Spotify remembered from last week, Brave from yesterday with a preset of its own.
fn with_remembered(app: &mut App, dir: &Path) {
    let file = dir.join("apps.toml");
    std::fs::write(
        &file,
        "[[app]]\nbinary = \"spotify\"\nname = \"Spotify\"\nlast_seen = 100\n\n\
         [[app]]\nbinary = \"brave\"\nname = \"Brave\"\noutput_preset = \"Volume Boost\"\n\
         last_seen = 200\n",
    )
    .expect("write the store");
    app.use_app_rules_file_for_tests(file);
}

#[test]
fn the_pane_lists_the_running_applications_first_each_with_the_lanes_it_uses() {
    let (mut app, engine, dir) = started();
    with_remembered(&mut app, dir.path());
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(
        &mut app,
        &engine,
        vec![
            stream(1, IN, &discord()),
            stream(2, IN, &obs()),
            stream(3, OUT, &discord()),
            stream(4, OUT, &battlefield()),
        ],
    );
    let rows = pane_rows(&app);
    if crossfx_core::PLATFORM.app_presets_at_once {
        assert_eq!(
            rows,
            [
                // Running, by name, each with a combo for the lanes it plays or records on.
                row("Battlefield 6", true, &[(OUT, Some("Gaming"))]),
                row("Discord", true, &[(OUT, None), (IN, None)]),
                row("OBS Studio", true, &[(IN, None)]),
                // Remembered, the most recently seen first. Their lanes are not known, so both, the
                // one Brave has a preset of its own on too.
                row("Brave", false, &[(OUT, Some("Volume Boost")), (IN, None)]),
                row("Spotify", false, &[(OUT, None), (IN, None)]),
            ]
        );
    } else {
        // Windows, design S §6: one output combo per application, the microphone has no rules.
        assert_eq!(
            rows,
            [
                row("Battlefield 6", true, &[(OUT, Some("Gaming"))]),
                row("Discord", true, &[(OUT, None)]),
                row("OBS Studio", true, &[(OUT, None)]),
                row("Brave", false, &[(OUT, Some("Volume Boost"))]),
                row("Spotify", false, &[(OUT, None)]),
            ]
        );
    }
}

#[test]
fn a_lane_heard_this_session_keeps_its_combo_after_the_application_leaves_it() {
    let (mut app, engine, _dir) = started();
    play(
        &mut app,
        &engine,
        vec![stream(1, OUT, &discord()), stream(2, IN, &discord())],
    );
    play(&mut app, &engine, vec![stream(1, OUT, &discord())]);
    let lanes: &[(DeviceDirection, Option<&str>)] = if crossfx_core::PLATFORM.app_presets_at_once {
        &[(OUT, None), (IN, None)]
    } else {
        &[(OUT, None)]
    };
    assert_eq!(pane_rows(&app), [row("Discord", true, lanes)]);
    // Quit: remembered, with the lanes it used.
    play(&mut app, &engine, Vec::new());
    assert_eq!(pane_rows(&app), [row("Discord", false, lanes)]);
    // A lane with a preset of its own always has its combo, heard or not (Linux; on Windows
    // the microphone has no rules and every row has the output combo only).
    play(&mut app, &engine, vec![stream(5, OUT, &battlefield())]);
    app.set_app_preset(&battlefield(), IN, Some("Headset"))
        .expect("set");
    let expected = if crossfx_core::PLATFORM.app_presets_at_once {
        row("Battlefield 6", true, &[(OUT, None), (IN, Some("Headset"))])
    } else {
        row("Battlefield 6", true, &[(OUT, None)])
    };
    assert_eq!(pane_rows(&app)[0], expected);
}

#[test]
fn choosing_a_preset_on_a_remembered_row_keeps_the_other_lanes_combo() {
    let (mut app, _engine, dir) = started();
    with_remembered(&mut app, dir.path());
    let spotify = key("spotify", "Spotify", "");
    let mut pane = app.settings_state();
    app.handle_settings(
        &SettingsAction::SetAppPreset {
            app: spotify,
            direction: IN,
            preset: Some("Clean".to_owned()),
        },
        &mut pane,
    );
    // Seen just now, so first; its lanes are still not known, so both stay on Linux, and on
    // Windows there is one output combo per application (design S §6).
    if crossfx_core::PLATFORM.app_presets_at_once {
        assert_eq!(
            pane_rows(&app),
            [
                row("Spotify", false, &[(OUT, None), (IN, Some("Clean"))]),
                row("Brave", false, &[(OUT, Some("Volume Boost")), (IN, None)]),
            ]
        );
    } else {
        assert_eq!(
            pane_rows(&app),
            [
                row("Spotify", false, &[(OUT, None)]),
                row("Brave", false, &[(OUT, Some("Volume Boost"))]),
            ]
        );
    }
    assert_eq!(pane.apps, app.app_rows());

    // Heard playing, it has the lane it plays on and the one it has a preset of its own on.
    let (mut app, engine, _dir) = started();
    play(&mut app, &engine, vec![stream(1, OUT, &brave())]);
    app.set_app_preset(&brave(), OUT, Some("Volume Boost"))
        .expect("set");
    assert_eq!(
        pane_rows(&app),
        [row("Brave", true, &[(OUT, Some("Volume Boost"))])]
    );
}

#[test]
fn a_general_rule_is_one_row_running_for_every_program_it_covers() {
    let (mut app, engine, _dir) = started();
    let by_name = key("", "Discord", "");
    app.set_app_preset(&by_name, IN, Some("Headset"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, IN, &discord())]);
    let expected = if crossfx_core::PLATFORM.app_presets_at_once {
        row("Discord", true, &[(IN, Some("Headset"))])
    } else {
        row("Discord", true, &[(OUT, None)])
    };
    assert_eq!(pane_rows(&app), [expected]);
    assert_eq!(app.app_rows()[0].app, by_name, "the rule's own key");
}

#[test]
fn choosing_in_the_pane_routes_the_application_at_once_and_the_row_says_so() {
    let (mut app, engine, _dir) = started();
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let _ = routes_sent(&engine);
    let mut pane = app.settings_state();
    assert_eq!(pane.apps.len(), 1);

    app.handle_settings(
        &SettingsAction::SetAppPreset {
            app: battlefield(),
            direction: OUT,
            preset: Some("Gaming".to_owned()),
        },
        &mut pane,
    );
    let routes = the_routes_sent(&engine);
    assert_eq!(route_of(&routes, &battlefield(), OUT).preset, "Gaming");
    assert_eq!(
        pane.apps[0].lanes,
        [AppLane {
            direction: OUT,
            preset: Some("Gaming".to_owned()),
        }]
    );

    // "CrossFX's preset": back on the lane.
    app.handle_settings(
        &SettingsAction::SetAppPreset {
            app: battlefield(),
            direction: OUT,
            preset: None,
        },
        &mut pane,
    );
    assert_eq!(the_routes_sent(&engine), Vec::<AppRoute>::new());
    assert_eq!(pane.apps[0].lanes[0].preset, None);
    assert_eq!(app.app_rules().preset_for(&battlefield(), OUT), None);
}

#[test]
fn a_preset_gone_under_the_open_pane_is_refused_and_changes_nothing() {
    let (mut app, engine, _dir) = started();
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let _ = routes_sent(&engine);
    let mut pane = app.settings_state();
    let before = pane.apps.clone();
    app.handle_settings(
        &SettingsAction::SetAppPreset {
            app: battlefield(),
            direction: OUT,
            preset: Some("Deleted a moment ago".to_owned()),
        },
        &mut pane,
    );
    assert!(routes_sent(&engine).is_empty());
    assert_eq!(pane.apps, before);
    assert_eq!(app.app_rules().preset_for(&battlefield(), OUT), None);
}

#[test]
fn the_cross_forgets_a_remembered_application_and_takes_a_running_ones_presets() {
    let (mut app, engine, _dir) = started();
    app.set_app_preset(&brave(), OUT, Some("Volume Boost"))
        .expect("set");
    app.set_app_preset(&battlefield(), OUT, Some("Gaming"))
        .expect("set");
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    let _ = routes_sent(&engine);
    let mut pane = app.settings_state();
    assert_eq!(pane.apps.len(), 2);

    app.handle_settings(&SettingsAction::ForgetApp(brave()), &mut pane);
    assert_eq!(
        pane.apps
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["Battlefield 6"]
    );
    assert_eq!(
        presets_of(&the_routes_sent(&engine)),
        [(OUT, battlefield(), "Gaming")],
        "Brave's rule is gone from the engine too, running or not"
    );

    app.handle_settings(&SettingsAction::ForgetApp(battlefield()), &mut pane);
    assert_eq!(the_routes_sent(&engine), Vec::<AppRoute>::new());
    assert_eq!(pane.apps.len(), 1, "still running, so still listed");
    assert!(pane.apps[0].lanes.iter().all(|lane| lane.preset.is_none()));
    assert!(!pane.apps[0].can_forget(), "nothing left to forget");
}

#[test]
fn the_open_pane_follows_the_applications_and_both_lanes_presets() {
    let (mut app, engine, _dir) = started();
    let mut pane = app.settings_state();
    assert!(pane.apps.is_empty());
    assert_eq!(pane.presets, ["Gaming", "Music", "Volume Boost"]);
    assert_eq!(pane.input_presets, ["Clean", "Headset"]);

    play(&mut app, &engine, vec![stream(1, OUT, &brave())]);
    app.refresh_settings_state(&mut pane);
    assert_eq!(
        pane.apps
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["Brave"]
    );
    // A rule chosen from the command line while the pane is open shows too.
    app.set_app_preset(&brave(), OUT, Some("Volume Boost"))
        .expect("set");
    app.refresh_settings_state(&mut pane);
    assert_eq!(
        pane.apps[0].lanes[0].preset.as_deref(),
        Some("Volume Boost")
    );
}

#[test]
fn the_window_knows_which_applications_the_engine_moved_and_the_preset_lists_tip_says_so() {
    // Linux's per-route list; Windows shows the rule in force in the preset box instead.
    if !crossfx_core::PLATFORM.app_presets_at_once {
        return;
    }
    let (mut app, engine, _dir) = started();
    play(
        &mut app,
        &engine,
        vec![
            on_route(1, OUT, &battlefield(), "Gaming"),
            on_route(2, IN, &discord(), "Headset"),
            stream(3, OUT, &brave()),
        ],
    );
    assert_eq!(
        app.state.routed_apps,
        [
            RoutedApp {
                direction: OUT,
                name: "Battlefield 6".to_owned(),
                preset: "Gaming".to_owned(),
            },
            RoutedApp {
                direction: IN,
                name: "Discord".to_owned(),
                preset: "Headset".to_owned(),
            },
        ]
    );
    app.handle(&[UiAction::SetEditDirection(OUT)]);
    assert_eq!(
        crossfx_ui::views::pro::routed_apps_tip(&app.state).as_deref(),
        Some("Battlefield 6 → Gaming")
    );
    app.handle(&[UiAction::SetEditDirection(IN)]);
    assert_eq!(
        crossfx_ui::views::pro::routed_apps_tip(&app.state).as_deref(),
        Some("Discord → Headset")
    );

    // Moved back onto its lane: the tip has nothing to say.
    play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
    assert!(app.state.routed_apps.is_empty());
    assert_eq!(crossfx_ui::views::pro::routed_apps_tip(&app.state), None);
}

// =============================================================================================
// Presets by application on Windows: the rule in force, edits and picks, waiting and the glide
// (item 3.6, design S ?4, ?5 and ?10)
// =============================================================================================

#[test]
fn glide_params_go_flat_through_a_layout_change_and_interpolate_effects() {
    use super::{glide_params, layout_changed};
    let mut start = DspParams {
        num_bands: 10,
        ..DspParams::default()
    };
    start.band_center_hz[0] = 31.25;
    start.band_boost_db[0] = 6.0;
    start.set_effect(Effect::Bass, 1.0);
    let mut target = DspParams {
        num_bands: 5,
        ..DspParams::default()
    };
    target.band_center_hz[0] = 62.5;
    target.band_boost_db[0] = 4.0;
    target.set_effect(Effect::Bass, 0.0);
    assert!(layout_changed(&start, &target));
    let quarter = glide_params(&start, &target, 0.25);
    assert_eq!(quarter.num_bands, 10);
    assert_eq!(quarter.band_center_hz[0], 31.25);
    assert!((quarter.band_boost_db[0] - 3.0).abs() < 1e-5, "{quarter:?}");
    assert!((quarter.effect(Effect::Bass) - 0.75).abs() < 1e-5);
    let half = glide_params(&start, &target, 0.5);
    assert_eq!(half.num_bands, 5);
    assert_eq!(half.band_center_hz[0], 62.5);
    assert_eq!(half.band_boost_db[0], 0.0, "layouts meet at flat");
    assert!((half.effect(Effect::Bass) - 0.5).abs() < 1e-5);
    let end = glide_params(&start, &target, 1.0);
    assert_eq!(end.num_bands, 5);
    assert_eq!(end.band_boost_db[0], 4.0);
    assert_eq!(end.effect(Effect::Bass), 0.0);
    assert!(!layout_changed(&start, &start));
}

#[test]
fn a_glide_never_plays_the_curve_of_an_equalizer_that_is_off() {
    use super::glide_params;
    let mut off = DspParams {
        eq_on: false,
        ..DspParams::default()
    };
    off.band_boost_db[0] = 10.0;
    let mut on = DspParams {
        eq_on: true,
        ..DspParams::default()
    };
    on.band_boost_db[0] = 4.0;
    // Off to on: the curve rises from flat, not from the hidden +10 dB.
    let first = glide_params(&off, &on, 0.05);
    assert!(first.eq_on);
    assert!((first.band_boost_db[0] - 0.2).abs() < 1e-5, "{first:?}");
    // On to off: the curve that is heard fades away before the equalizer goes off.
    let first = glide_params(&on, &off, 0.05);
    assert!(first.eq_on);
    assert!((first.band_boost_db[0] - 3.8).abs() < 1e-5, "{first:?}");
    let last = glide_params(&on, &off, 0.95);
    assert!(last.eq_on && (last.band_boost_db[0] - 0.2).abs() < 1e-5);
    // The end is the target exactly, its hidden gains included.
    let end = glide_params(&on, &off, 1.0);
    assert!(!end.eq_on);
    assert_eq!(end.band_boost_db[0], 10.0);
    // Off on both sides stays off; on both sides moves as before.
    assert!(!glide_params(&off, &off, 0.5).eq_on);
    let mut other = on;
    other.band_boost_db[0] = 8.0;
    assert_eq!(glide_params(&on, &other, 0.5).band_boost_db[0], 6.0);
}

#[cfg(windows)]
mod windows_rule_tests {
    use super::*;
    use clap::Parser as _;
    use crossfx_core::i18n::tr_args;
    use crossfx_core::messages::AudioToUi;
    use crossfx_ui::state::{RULE_BY_APP_JUST_CHANGED, RULE_BY_APP_OVERRIDE_NOTICE};
    use std::time::{Duration, Instant};

    fn rule(app: &mut App, key: &AppKey, preset: &str) {
        app.set_app_preset(key, OUT, Some(preset)).expect("rule");
    }

    fn force(app: &mut App, key: Option<AppKey>, now: Instant) {
        app.receive_at(AudioToUi::AppInForce(key), now);
    }

    fn select_output(app: &mut App, name: &str) {
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        let at = app
            .state
            .presets
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"));
        app.handle(&[UiAction::SelectPreset(at)]);
    }

    fn heard(app: &App) -> Option<&str> {
        app.state.preset().map(|p| p.name.as_str())
    }

    fn run_line(app: &mut App, args: &[&str]) -> crate::commands::Outcome {
        let cli =
            crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args.iter().copied()))
                .expect("parses");
        crate::commands::run(app, &cli.commands())
    }

    #[test]
    fn a_rule_loads_its_preset_for_the_engine_and_adopts_nothing() {
        let (mut app, engine, _dir) = started();
        assert_eq!(heard(&app), Some("Music"));
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
        assert_eq!(app.app_rule_preset(), Some("Gaming"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.state.rule_app.as_deref(), Some("Battlefield 6"));
        assert_eq!(app.state.preset_label(), "Gaming \u{00b7} Battlefield 6");
        let row = app
            .app_rows()
            .into_iter()
            .find(|row| row.name == "Battlefield 6")
            .expect("the application's row");
        assert!(row.in_force);
        assert_eq!(row.lanes.len(), 1, "one output combo on Windows");
        assert_eq!(row.lanes[0].direction, OUT);
        assert_eq!(row.lanes[0].preset.as_deref(), Some("Gaming"));
        assert_eq!(app.tray_state().rule_app.as_deref(), Some("Battlefield 6"));
        assert!(
            app.tray_state()
                .tooltip()
                .contains("Gaming \u{00b7} Battlefield 6"),
            "{}",
            app.tray_state().tooltip()
        );
        assert!(
            app.rule_tooltip()
                .is_some_and(|tip| tip.contains("Battlefield 6"))
        );
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.output.preset.as_deref(), Some("Gaming"));
        let status = doc.output.app_rule.as_ref().expect("output.app_rule");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.binary, "bf6.exe");
        assert_eq!(status.preset, "Gaming");
        assert_eq!(status.own_preset, "Music");
        assert!(
            crate::commands::status_report(&app)
                .contains("app rule: Gaming, for Battlefield 6 (own preset: Music)"),
            "{}",
            crate::commands::status_report(&app)
        );
        assert!(
            (engine.params().unwrap().effect(Effect::Bass) - 0.6).abs() < 0.01,
            "{}",
            engine.params().unwrap().effect(Effect::Bass)
        );

        force(&mut app, None, t + Duration::from_millis(100));
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.state.rule_app, None);
        assert_eq!(app.settings().output_preset, "Music");
        assert!(
            !app.app_rows()
                .iter()
                .find(|row| row.name == "Battlefield 6")
                .is_some_and(|row| row.in_force)
        );
    }

    #[test]
    fn a_hand_pick_over_a_rule_is_an_override_without_touching_the_users_own() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        select_output(&mut app, "Volume Boost");
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert!(app.state.rule_app.is_none(), "plain picked name");
        assert_eq!(app.settings().output_preset, "Music");
        assert!(
            app.rule_override_notice()
                .is_some_and(|notice| notice.contains("Battlefield 6"))
        );
        // The hand pick is edited like any preset; the rule is still the application in force.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert!(
            app.app_rows()
                .iter()
                .find(|row| row.name == "Battlefield 6")
                .is_some_and(|row| row.in_force)
        );
        // Picking the rule's own preset again ends the override.
        select_output(&mut app, "Gaming");
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.state.rule_app.as_deref(), Some("Battlefield 6"));
        assert_eq!(app.settings().output_preset, "Music");
        // Giving way brings the user's own back, not the override.
        force(&mut app, None, t + Duration::from_secs(1));
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[test]
    fn edits_of_the_rule_preset_are_stashed_and_come_back_with_it() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings().output_preset, "Music");
        force(&mut app, None, t + Duration::from_secs(1));
        assert_eq!(heard(&app), Some("Music"));
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        force(&mut app, Some(battlefield()), t + Duration::from_secs(2));
        assert_eq!(heard(&app), Some("Gaming"));
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert!(
            (app.state.effects[Effect::Bass as usize] - 7.0).abs() < 0.05,
            "{}",
            app.state.effects[Effect::Bass as usize]
        );
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[test]
    fn overwrite_and_undo_act_on_the_heard_preset_only_when_still_offered() {
        let (mut app, _engine, _dir) = started();
        with_raid(&mut app);
        // A user preset of its own for the rule, with the user's own kept distinct.
        app.settings.output_preset = "Music".to_owned();
        rule(&mut app, &battlefield(), "Raid");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Raid"));
        // Overwrite refuses when offered for another preset, and changes no file.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert!(!app.overwrite_preset_opened_for(OUT, "Music"));
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert!(app.overwrite_preset_opened_for(OUT, "Raid"));
        assert_eq!(app.settings().output_preset, "Music");
        // Undo refuses for another preset, then acts on Raid, still adopting nothing.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        assert!(!app.undo_preset_changes_opened_for(OUT, "Music"));
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert!(app.undo_preset_changes_opened_for(OUT, "Raid"));
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[test]
    fn save_as_rename_delete_and_reset_under_a_rule_keep_the_users_own() {
        let (mut app, _engine, _dir) = started();
        // A user preset of the rule's own, with the user's own kept distinct.
        select_output(&mut app, "Gaming");
        app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
        app.settings.output_preset = "Music".to_owned();
        rule(&mut app, &battlefield(), "RulePreset");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("RulePreset"));
        // Save as new: the new preset is saved, plays as an override, and is not the own one.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".to_owned())]);
        assert_eq!(heard(&app), Some("Mine"));
        assert_eq!(app.app_rule_override(), Some("Mine"));
        assert_eq!(app.settings().output_preset, "Music");
        assert!(app.lane_has_preset(OUT, "Mine"));
        // Rename the override: the rule keeps its own name, the own stays Music.
        app.rename_preset("Mine2");
        assert_eq!(heard(&app), Some("Mine2"));
        assert_eq!(app.app_rule_override(), Some("Mine2"));
        assert_eq!(app.settings().output_preset, "Music");
        // Deleting the override brings the rule's own back.
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(heard(&app), Some("RulePreset"));
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.settings().output_preset, "Music");
        // Reset presets reloads the heard preset; the own file is read on return.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 5.0)]);
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
        assert_eq!(heard(&app), Some("RulePreset"));
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings().output_preset, "Music");
        // Deleting the rule's own preset ends its rules and loads the user's own.
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.app_rules().preset_for(&battlefield(), OUT), None);
    }

    #[test]
    fn automatic_switches_wait_for_a_held_control_a_dialog_and_a_tuning_wait() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        app.set_rule_control_held(true, t);
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Music"), "held control blocks the switch");
        app.set_rule_control_held(false, t + Duration::from_millis(200));
        app.tend_app_rule(t + Duration::from_millis(2_100));
        assert_eq!(heard(&app), Some("Music"), "and for 2 s after");
        app.tend_app_rule(t + Duration::from_millis(2_201));
        assert_eq!(heard(&app), Some("Gaming"));

        let t2 = t + Duration::from_secs(5);
        app.set_preset_dialog_open(true, t2);
        force(&mut app, None, t2);
        assert_eq!(heard(&app), Some("Gaming"));
        app.set_preset_dialog_open(false, t2 + Duration::from_millis(10));
        app.tend_app_rule(t2 + Duration::from_millis(2_000));
        assert_eq!(heard(&app), Some("Gaming"));
        app.tend_app_rule(t2 + Duration::from_millis(2_011));
        assert_eq!(heard(&app), Some("Music"));

        // Tuning: after an edit with the window in front, switches wait until 60 s without input.
        app.set_window_focused(true);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
        let now = Instant::now();
        force(&mut app, Some(battlefield()), now);
        assert_eq!(heard(&app), Some("Music"));
        app.note_window_input(now + Duration::from_secs(30));
        app.tend_app_rule(now + Duration::from_secs(31));
        assert_eq!(heard(&app), Some("Music"));
        app.tend_app_rule(now + Duration::from_secs(91));
        assert_eq!(heard(&app), Some("Gaming"));
        app.set_window_focused(false);
    }

    #[test]
    fn a_switch_while_sounding_glides_for_a_second_and_an_edit_ends_it() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Gaming"), "the window shows it at once");
        assert!(app.apps.glide.is_some(), "the parameters glide");
        let before = engine.params().expect("published").effect(Effect::Bass);
        assert!((before - 0.0).abs() < 0.05, "{before}");
        app.advance_glide(t + Duration::from_millis(500));
        let mid = engine.params().expect("published").effect(Effect::Bass);
        assert!(
            mid > 0.15 && mid < 0.45,
            "halfway between {before} and 0.6: {mid}"
        );
        app.advance_glide(t + Duration::from_millis(1_000));
        let end = engine.params().expect("published").effect(Effect::Bass);
        assert!((end - 0.6).abs() < 0.02, "reaches the target: {end}");
        assert!(app.apps.glide.is_none());

        // A new switch glides, and an edit ends it at once with the edit published.
        force(&mut app, None, t + Duration::from_secs(2));
        assert!(app.apps.glide.is_some());
        app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
        assert!(app.apps.glide.is_none());
        let params = app.played_params();
        assert!(params.effect(Effect::Bass) > 0.0);
        assert_eq!(
            engine.params().expect("published").effect(Effect::Bass),
            params.effect(Effect::Bass)
        );
    }

    /// R2 (1.3): in APO mode the rule works as in the lane modes. The parameters the APO writer
    /// puts into the effect's blob are the engine's, so they carry the glide and its target.
    #[test]
    fn a_rule_glides_and_reports_itself_in_apo_mode_too() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let mut resolution = crossfx_core::audio_mode::resolve(
            &crossfx_core::AudioMode::Cable,
            &crossfx_core::audio_mode::ModeFacts::default(),
        );
        resolution.chosen = crossfx_core::AudioMode::Apo;
        resolution.effective = Some(crossfx_core::audio_mode::Entry::Apo);
        resolution.unavailable = None;
        app.audio_mode = Some(resolution);
        app.state.output_active = true;
        let t = Instant::now();
        app.receive_at(
            AudioToUi::AppStreams(vec![AppStream {
                id: 100,
                direction: OUT,
                app: battlefield(),
                route: None,
            }]),
            t,
        );
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some(), "the parameters glide");
        app.advance_glide(t + Duration::from_millis(1_000));
        let params = engine.params().expect("published");
        assert!((params.effect(Effect::Bass) - 0.6).abs() < 0.02);

        let status = run_line(&mut app, &["--status"]);
        assert!(!status.failed, "{}", status.stderr);
        assert!(
            status.stdout.contains("app rule: Gaming"),
            "{}",
            status.stdout
        );
        let list = run_line(&mut app, &["--list-apps"]);
        assert!(!list.failed, "{}", list.stderr);
        assert!(list.stdout.contains("Battlefield 6"), "{}", list.stdout);
        let set = run_line(&mut app, &["--app-preset=Battlefield 6=Music"]);
        assert!(!set.failed, "{}", set.stderr);
        assert_eq!(app.app_rule_preset(), Some("Music"));
        assert_eq!(heard(&app), Some("Music"), "a rule change acts at once");
    }

    #[test]
    fn command_line_undo_overwrite_and_preset_replies_speak_the_rule() {
        let (mut app, _engine, _dir) = started();
        with_raid(&mut app);
        assert_eq!(app.settings().output_preset, "Raid");
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        // --preset while a rule is in force plays it and says until when.
        let outcome = run_line(&mut app, &["--preset=Raid"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(app.app_rule_override(), Some("Raid"));
        assert_eq!(
            outcome.stderr,
            tr_args(RULE_BY_APP_OVERRIDE_NOTICE, &["Battlefield 6"])
        );
        assert_eq!(app.settings().output_preset, "Raid");
        // --overwrite_preset and --undo_preset are refused for 3 s after the automatic switch.
        app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
        app.apps.last_auto_switch = Some((Instant::now(), "Gaming".to_owned()));
        let refused = run_line(&mut app, &["--overwrite_preset"]);
        assert!(refused.failed);
        assert_eq!(
            refused.stderr,
            tr_args(RULE_BY_APP_JUST_CHANGED, &["Gaming"])
        );
        app.apps.last_auto_switch = Some((Instant::now(), "Gaming".to_owned()));
        let refused = run_line(&mut app, &["--undo_preset"]);
        assert!(refused.failed);
        assert_eq!(
            refused.stderr,
            tr_args(RULE_BY_APP_JUST_CHANGED, &["Gaming"])
        );
        // Once the 3 s are up they act on the preset heard and name it in the reply.
        app.apps.last_auto_switch =
            Some((Instant::now() - Duration::from_secs(4), "Gaming".to_owned()));
        let outcome = run_line(&mut app, &["--undo_preset"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(outcome.stdout, "Raid");
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings().output_preset, "Raid");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
        app.apps.last_auto_switch =
            Some((Instant::now() - Duration::from_secs(4), "Gaming".to_owned()));
        let outcome = run_line(&mut app, &["--overwrite_preset"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(outcome.stdout, "Raid");
        assert_eq!(app.settings().output_preset, "Raid");
    }

    fn heard_output(app: &App) -> Option<String> {
        app.lane_preset(OUT).map(|(name, _)| name.to_owned())
    }

    fn fallback() -> AppKey {
        key("bf6.exe", "bf6", "")
    }

    fn block_autosave(dir: &std::path::Path) {
        let user = dir.join("user");
        std::fs::create_dir_all(&user).expect("user directory");
        let slot = user.join("AutoSave");
        let _ = std::fs::remove_dir_all(&slot);
        let _ = std::fs::remove_file(&slot);
        std::fs::write(&slot, b"not a directory").expect("blocker");
    }

    #[test]
    fn a_glide_ends_at_its_target_on_input_switch_and_a_mic_edit_and_glides_while_input_is_shown() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some());
        app.advance_glide(t + Duration::from_millis(300));
        let mid = engine.params().expect("published").effect(Effect::Bass);
        assert!(mid > 0.05 && mid < 0.5, "mid-glide: {mid}");
        let input_before = *app.input_params();
        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert!(app.apps.glide.is_none(), "switching lanes ends the glide");
        assert_eq!(app.state.direction, IN);
        assert_eq!(heard_output(&app).as_deref(), Some("Gaming"));
        assert!(
            (engine.params().expect("published").effect(Effect::Bass) - 0.6).abs() < 0.02,
            "lands on the target: {:?}",
            engine.params().expect("published").effect(Effect::Bass)
        );
        assert_eq!(
            engine.input_params().expect("published"),
            input_before,
            "the microphone's snapshot is untouched"
        );

        // The output lane glides for a second while the microphone is the edit direction, with
        // the microphone's controls, preset and snapshot untouched.
        force(&mut app, None, t + Duration::from_secs(2));
        assert_eq!(app.state.direction, IN);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Clean"));
        assert!(app.apps.glide.is_some(), "the output glide still runs");
        let before = engine.params().expect("published").effect(Effect::Bass);
        assert!(
            (before - 0.6).abs() < 0.02,
            "the new target is not published before the glide steps: {before}"
        );
        let input_before = *app.input_params();
        app.advance_glide(t + Duration::from_secs(2) + Duration::from_millis(500));
        let mid = engine.params().expect("published").effect(Effect::Bass);
        assert!(mid > 0.1 && mid < 0.5, "mid-glide towards Music: {mid}");
        assert_eq!(
            engine.input_params().expect("published"),
            input_before,
            "input snapshot unchanged while the output glides"
        );
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Clean"));
        assert_eq!(heard_output(&app).as_deref(), Some("Music"));

        // A microphone edit ends the output glide at its target and publishes the edited input
        // snapshot with it.
        app.handle(&[UiAction::SetBandGain(0, 7.0)]);
        assert!(app.apps.glide.is_none());
        let target = engine.params().expect("published").effect(Effect::Bass);
        assert!(target.abs() < 0.05, "lands on Music: {target}");
        assert!(
            (engine.input_params().expect("published").bands().1[0] - 7.0).abs() < 0.01,
            "the microphone edit is published"
        );
        assert_eq!(app.state.direction, IN);
        assert!(app.state.preset().is_some_and(|p| p.modified));
    }

    #[test]
    fn a_failed_stash_while_gliding_keeps_the_old_glide_and_lands_it() {
        let (mut app, engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        rule(&mut app, &brave(), "Volume Boost");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some());
        app.advance_glide(t + Duration::from_millis(200));
        // Make the target preset look edited (unsaved changes to stash) and make the autosave
        // impossible, then a new automatic switch tries to load Volume Boost.
        let selected = app.state.selected_preset.expect("Gaming selected");
        app.state.presets[selected].modified = true;
        block_autosave(dir.path());
        force(&mut app, Some(brave()), t + Duration::from_millis(300));
        assert!(app.apps.rule_stash_failed);
        assert_eq!(
            heard_output(&app).as_deref(),
            Some("Gaming"),
            "no switch happened"
        );
        assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
        assert!(app.apps.glide.is_some(), "the old glide is still in place");
        app.advance_glide(t + Duration::from_secs(1));
        let end = engine.params().expect("published").effect(Effect::Bass);
        assert!(
            (end - 0.6).abs() < 0.02,
            "the old glide lands on its target, not an intermediate: {end}"
        );
        assert!(app.apps.glide.is_none());
    }

    #[test]
    fn a_failed_load_while_gliding_lands_the_users_own_preset() {
        let (mut app, engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        rule(&mut app, &brave(), "Volume Boost");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some());
        app.advance_glide(t + Duration::from_millis(250));
        // Make Volume Boost listed but unreadable: its file is gone.
        std::fs::remove_file(dir.path().join("factory").join("Volume Boost.fac"))
            .expect("remove Volume Boost");
        force(&mut app, Some(brave()), t + Duration::from_millis(350));
        assert_eq!(app.apps.rule_load_failed.as_deref(), Some("Volume Boost"));
        assert!(app.apps.glide.is_none(), "no glide is left running");
        assert_eq!(
            heard_output(&app).as_deref(),
            Some("Music"),
            "the user's own preset is back"
        );
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.app_rule_override(), None);
        let end = engine.params().expect("published").effect(Effect::Bass);
        assert!(
            end.abs() < 0.05,
            "the engine landed on the user's own preset, not an intermediate: {end}"
        );
        assert!(
            app.state
                .notification
                .as_deref()
                .is_some_and(|notice| notice.contains("Volume Boost")),
            "{:?}",
            app.state.notification
        );
    }

    #[test]
    fn explicit_rule_changes_and_forget_act_at_once_under_every_wait() {
        #[derive(Clone, Copy, Debug)]
        enum Wait {
            Held,
            Dialog,
            Tuning,
        }
        #[derive(Clone, Copy, Debug)]
        enum Action {
            Set,
            Named,
            Forget,
        }
        for wait in [Wait::Held, Wait::Dialog, Wait::Tuning] {
            for action in [Action::Set, Action::Named, Action::Forget] {
                for override_on in [false, true] {
                    let (mut app, _engine, _dir) = started();
                    rule(&mut app, &battlefield(), "Gaming");
                    let t = Instant::now();
                    force(&mut app, Some(battlefield()), t);
                    assert_eq!(heard(&app), Some("Gaming"));
                    app.apps.last_auto_switch = None;
                    if override_on {
                        select_output(&mut app, "Volume Boost");
                        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
                    }
                    match wait {
                        Wait::Held => {
                            app.set_rule_control_held(true, t + Duration::from_millis(10))
                        }
                        Wait::Dialog => {
                            app.set_preset_dialog_open(true, t + Duration::from_millis(10));
                        }
                        Wait::Tuning => {
                            app.set_window_focused(true);
                            app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
                            app.note_rule_edit(t + Duration::from_millis(10));
                        }
                    }
                    match action {
                        Action::Set => {
                            assert_eq!(
                                app.set_app_preset(&battlefield(), OUT, Some("Volume Boost")),
                                Ok(true)
                            );
                            assert_eq!(heard(&app), Some("Volume Boost"), "{wait:?} {action:?}");
                            assert_eq!(app.app_rule_override(), None);
                            assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
                        }
                        Action::Named => {
                            let done = app
                                .set_named_app_preset("bf6.exe", OUT, Some("Volume Boost"))
                                .expect("rule");
                            assert!(done.changed);
                            assert_eq!(heard(&app), Some("Volume Boost"), "{wait:?} {action:?}");
                            assert_eq!(app.app_rule_override(), None);
                            assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
                        }
                        Action::Forget => {
                            assert!(app.forget_app(&battlefield()));
                            assert_eq!(heard(&app), Some("Music"), "{wait:?} {action:?}");
                            assert_eq!(app.app_rule_override(), None);
                            assert_eq!(app.app_rule_in_force(), None);
                            assert_eq!(app.app_rules().preset_for(&battlefield(), OUT), None);
                        }
                    }
                    assert_eq!(app.settings().output_preset, "Music");
                    assert!(
                        app.auto_switch_refusal(Instant::now()).is_none(),
                        "an explicit rule change is not an automatic switch: {wait:?} {action:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_explicit_rule_change_that_cannot_stash_still_updates_state_and_status() {
        let (mut app, _engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        assert!(app.state.preset().is_some_and(|p| p.modified));
        select_output(&mut app, "Gaming"); // no-op pick of the rule's own preset? keep clean
        app.set_rule_control_held(true, t);
        app.set_preset_dialog_open(true, t);
        block_autosave(dir.path());
        assert_eq!(
            app.set_app_preset(&battlefield(), OUT, Some("Volume Boost")),
            Ok(true)
        );
        assert!(app.apps.rule_stash_failed);
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
        assert_eq!(app.app_rule_preset(), Some("Volume Boost"));
        assert_eq!(
            app.state.rule_app, None,
            "shown sound is not the new rule preset yet"
        );
        let doc = crate::commands::status_document(&app);
        let status = doc.output.app_rule.expect("the rule in force");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.preset, "Volume Boost");
        assert_eq!(status.own_preset, "Music");
        assert_eq!(doc.output.preset.as_deref(), Some("Gaming"));

        // Forgetting the application under the same failed stash ends the rule state at once.
        rule(&mut app, &battlefield(), "Gaming"); // app_presets_changed clears stash_failed
        app.apps.rule_in_force = Some(battlefield());
        app.apps.glide = None;
        app.apps.rule_stash_failed = false;
        block_autosave(dir.path());
        assert!(app.forget_app(&battlefield()));
        assert!(app.apps.rule_stash_failed);
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.app_rule_preset(), None);
        let doc = crate::commands::status_document(&app);
        assert!(doc.output.app_rule.is_none());
        assert_eq!(doc.preset, "Gaming*");
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[test]
    fn deleting_an_override_under_a_rule_takes_the_explicit_path_under_ui_waits() {
        let (mut app, engine, _dir) = started();
        // The rule's own user preset and a hand pick of another user preset.
        select_output(&mut app, "Gaming");
        app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
        select_output(&mut app, "Gaming");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".to_owned())]);
        app.settings.output_preset = "Music".to_owned();
        app.settings_dirty = true;
        rule(&mut app, &battlefield(), "RulePreset");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("RulePreset"));
        select_output(&mut app, "Mine");
        assert_eq!(app.app_rule_override(), Some("Mine"));
        assert_eq!(heard(&app), Some("Mine"));
        // The menu/confirm is open, the window has focus with an edit in progress and the
        // output is sounding: an automatic switch would wait 2-60 s and glide.
        app.state.output_active = true;
        app.state.audio_active = true;
        app.set_window_focused(true);
        app.set_rule_control_held(true, t + Duration::from_millis(10));
        app.set_preset_dialog_open(true, t + Duration::from_millis(10));
        app.note_rule_edit(t + Duration::from_millis(10));
        app.apps.last_auto_switch = None;

        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(
            heard(&app),
            Some("RulePreset"),
            "the rule's preset resumes at once"
        );
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
        assert!(
            app.apps.glide.is_none(),
            "no 1 s glide on the explicit path"
        );
        assert!(
            app.apps.last_auto_switch.is_none(),
            "deleting the override is not an automatic switch"
        );
        assert!(app.auto_switch_refusal(Instant::now()).is_none());
        assert_eq!(
            app.state.preset().map(|preset| preset.name.as_str()),
            Some("RulePreset"),
            "the selection follows the rule's preset, not the neighbour"
        );
        assert_eq!(app.state.rule_app.as_deref(), Some("Battlefield 6"));
        assert_eq!(
            engine.params().expect("published"),
            app.played_params(),
            "the engine runs the rule's preset now"
        );
        assert!(
            (engine.params().expect("published").effect(Effect::Bass) - 0.6).abs() < 0.02,
            "{:?}",
            engine.params().expect("published").effect(Effect::Bass)
        );
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.output.preset.as_deref(), Some("RulePreset"));
        assert_eq!(doc.preset, "RulePreset");
        let status = doc.output.app_rule.expect("the rule stays in force");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.preset, "RulePreset");
        assert_eq!(status.own_preset, "Music");
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[derive(Clone, Copy, Debug)]
    enum Recovery {
        Undo,
        Save,
        Select,
        Autosave,
    }

    #[test]
    fn a_failed_stash_latch_clears_on_undo_save_select_and_autosave() {
        for recovery in [
            Recovery::Undo,
            Recovery::Save,
            Recovery::Select,
            Recovery::Autosave,
        ] {
            let (mut app, _engine, dir) = started();
            select_output(&mut app, "Gaming");
            app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
            app.settings.output_preset = "Music".to_owned();
            app.settings_dirty = true;
            rule(&mut app, &battlefield(), "RulePreset");
            rule(&mut app, &brave(), "Volume Boost");
            let t = Instant::now();
            force(&mut app, Some(battlefield()), t);
            assert_eq!(heard(&app), Some("RulePreset"), "{recovery:?}");
            app.apps.last_auto_switch = None;
            app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
            assert!(app.state.preset().is_some_and(|p| p.modified));
            block_autosave(dir.path());
            // Brave becomes wanted: the automatic switch cannot stash RulePreset's edits.
            force(&mut app, Some(brave()), t + Duration::from_millis(100));
            assert!(app.apps.rule_stash_failed, "{recovery:?}");
            assert_eq!(heard(&app), Some("RulePreset"), "{recovery:?}");
            assert_eq!(
                app.app_rule_in_force(),
                Some(&battlefield()),
                "{recovery:?}"
            );
            assert_eq!(
                app.rule_deadline(t + Duration::from_secs(1)),
                None,
                "{recovery:?}: the failed latch stops automatic switching"
            );
            // The disk is writable again; the operation clears the latch and the switch runs.
            std::fs::remove_file(dir.path().join("user").join("AutoSave")).expect("unblock");
            match recovery {
                Recovery::Undo => {
                    app.handle(&[UiAction::UndoPresetChanges]);
                    assert!(!app.apps.rule_stash_failed, "{recovery:?}");
                    assert_eq!(heard(&app), Some("Volume Boost"), "{recovery:?}");
                }
                Recovery::Save => {
                    app.handle(&[UiAction::SavePreset]);
                    assert!(!app.apps.rule_stash_failed, "{recovery:?}");
                    app.poll_audio_at(t + Duration::from_secs(1));
                    assert_eq!(heard(&app), Some("Volume Boost"), "{recovery:?}");
                }
                Recovery::Select => {
                    select_output(&mut app, "Volume Boost");
                    assert!(!app.apps.rule_stash_failed, "{recovery:?}");
                    app.poll_audio_at(t + Duration::from_secs(1));
                    assert_eq!(heard(&app), Some("Volume Boost"), "{recovery:?}");
                }
                Recovery::Autosave => {
                    let due = app.autosave_due.expect("an edit is due to autosave");
                    app.poll_audio_at(due + Duration::from_secs(1));
                    assert!(!app.apps.rule_stash_failed, "{recovery:?}");
                    assert_eq!(heard(&app), Some("Volume Boost"), "{recovery:?}");
                }
            }
            assert_eq!(app.app_rule_in_force(), Some(&brave()), "{recovery:?}");
            assert_eq!(app.settings().output_preset, "Music", "{recovery:?}");
        }
    }

    #[test]
    fn a_rule_that_ended_on_a_failed_stash_gives_the_own_preset_back_after_the_autosave() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum End {
            Left,
            PowerOff,
        }
        for end in [End::Left, End::PowerOff] {
            let (mut app, _engine, dir) = started();
            select_output(&mut app, "Gaming");
            app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
            app.settings.output_preset = "Music".to_owned();
            app.settings_dirty = true;
            rule(&mut app, &battlefield(), "RulePreset");
            let t = Instant::now();
            force(&mut app, Some(battlefield()), t);
            app.apps.last_auto_switch = None;
            app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
            block_autosave(dir.path());
            match end {
                End::Left => force(&mut app, None, t + Duration::from_millis(100)),
                End::PowerOff => app.end_rule_on_power_off(t + Duration::from_millis(100)),
            }
            assert!(app.apps.rule_stash_failed, "{end:?}");
            assert_eq!(app.app_rule_in_force(), None, "{end:?}");
            assert_eq!(heard(&app), Some("RulePreset"), "{end:?}");
            assert_eq!(app.rule_deadline(t), None, "{end:?}: nothing to retry yet");
            // The disk is writable again: the next autosave keeps the edits, and the user's own
            // preset is back without another rule or a pick.
            std::fs::remove_file(dir.path().join("user").join("AutoSave")).expect("unblock");
            if end == End::PowerOff {
                app.state.power = false;
            }
            let due = app.autosave_due.expect("an edit is due to autosave");
            app.poll_audio_at(due + Duration::from_secs(1));
            app.poll_audio_at(due + Duration::from_secs(5));
            assert_eq!(heard(&app), Some("Music"), "{end:?}");
            assert_eq!(app.settings().output_preset, "Music", "{end:?}");
            assert!(!app.apps.own_preset_due, "{end:?}");
        }
    }

    #[test]
    fn overwriting_leaves_the_applications_preset_alone_until_the_own_one_is_back() {
        let (mut app, _engine, dir) = started();
        select_output(&mut app, "Gaming");
        app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
        app.settings.output_preset = "Music".to_owned();
        app.settings_dirty = true;
        rule(&mut app, &battlefield(), "RulePreset");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        app.apps.last_auto_switch = None;
        app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
        block_autosave(dir.path());
        force(&mut app, None, t + Duration::from_millis(100));
        assert!(app.apps.own_preset_due);
        let file = dir.path().join("user").join("RulePreset.fac");
        let saved = std::fs::read(&file).expect("the rule's preset");
        let words = tr_args(RULE_BY_APP_JUST_CHANGED, &["RulePreset"]);

        let menu = app.preset_menu();
        assert!(!menu.overwrite);
        assert!(menu.save_new, "the edits can still go under a new name");
        app.state.dismiss_notification();
        app.handle(&[UiAction::SavePreset]);
        assert_eq!(app.state.notification.as_deref(), Some(words.as_str()));
        assert!(app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings().output_preset, "Music");
        assert!(!app.overwrite_preset_opened_for(OUT, "RulePreset"));
        assert_eq!(
            run_line(&mut app, &["--overwrite_preset"]).stderr,
            words,
            "the command line too"
        );
        assert_eq!(std::fs::read(&file).expect("still there"), saved);

        // An autosave that fails is tried again by itself, and then the own preset is back and
        // the commands act on it as ever.
        let due = app.autosave_due.expect("an edit is due to autosave");
        app.poll_audio_at(due);
        assert!(app.apps.own_preset_due);
        let again = app.autosave_due.expect("tried again without another edit");
        std::fs::remove_file(dir.path().join("user").join("AutoSave")).expect("unblock");
        app.poll_audio_at(again);
        app.poll_audio_at(again + Duration::from_secs(5));
        assert_eq!(heard(&app), Some("Music"));
        app.handle(&[UiAction::SetEffect(Effect::Bass, 2.0)]);
        assert!(app.preset_menu().undo);
        app.handle(&[UiAction::UndoPresetChanges]);
        assert!(app.state.preset().is_some_and(|p| !p.modified));
        assert_eq!(app.settings().output_preset, "Music");
    }

    #[test]
    fn undo_gives_the_own_preset_back_while_the_preset_folder_cannot_be_written() {
        #[derive(Clone, Copy, Debug)]
        enum Undo {
            Button,
            Menu,
            CommandLine,
        }
        for (undo, power) in [
            (Undo::Button, true),
            (Undo::Button, false),
            (Undo::Menu, true),
            (Undo::CommandLine, true),
        ] {
            let (mut app, _engine, dir) = started();
            app.settings.output_preset = "Music".to_owned();
            app.settings_dirty = true;
            rule(&mut app, &battlefield(), "Gaming");
            let t = Instant::now();
            force(&mut app, Some(battlefield()), t);
            app.apps.last_auto_switch = None;
            app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
            // A file where the user presets' folder is to be: nothing of theirs can be written.
            let user = dir.path().join("user");
            let _ = std::fs::remove_dir_all(&user);
            std::fs::write(&user, b"in the way").expect("block the folder");
            if power {
                force(&mut app, None, t + Duration::from_millis(100));
            } else {
                app.end_rule_on_power_off(t + Duration::from_millis(100));
                app.state.power = false;
            }
            assert!(app.apps.own_preset_due, "{undo:?} {power}");
            select_output(&mut app, "Volume Boost");
            assert_eq!(heard(&app), Some("Gaming"), "a pick cannot stash the edits");
            assert!(app.preset_menu().undo, "{undo:?} {power}");
            match undo {
                Undo::Button => app.handle(&[UiAction::UndoPresetChanges]),
                Undo::Menu => app.handle(&[UiAction::UndoPresetChangesFor {
                    direction: OUT,
                    name: "Gaming".to_owned(),
                }]),
                Undo::CommandLine => {
                    assert_eq!(run_line(&mut app, &["--undo_preset"]).stderr, "");
                }
            }
            app.poll_audio_at(t + Duration::from_secs(5));
            app.poll_audio_at(t + Duration::from_secs(10));
            assert_eq!(heard(&app), Some("Music"), "{undo:?} {power}");
            assert!(app.state.preset().is_some_and(|p| !p.modified));
            assert_eq!(app.settings().output_preset, "Music", "{undo:?} {power}");
            assert!(!app.apps.own_preset_due, "{undo:?} {power}");
            // And presets can be picked again.
            select_output(&mut app, "Volume Boost");
            assert_eq!(heard(&app), Some("Volume Boost"), "{undo:?} {power}");
        }
    }

    #[test]
    fn a_pick_after_a_failed_stash_is_the_users_own_and_nothing_takes_it_back() {
        let (mut app, _engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        app.apps.last_auto_switch = None;
        app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
        block_autosave(dir.path());
        force(&mut app, None, t + Duration::from_millis(100));
        assert!(app.apps.own_preset_due);
        std::fs::remove_file(dir.path().join("user").join("AutoSave")).expect("unblock");
        select_output(&mut app, "Volume Boost");
        app.poll_audio_at(t + Duration::from_secs(90));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.settings().output_preset, "Volume Boost");
        assert!(!app.apps.own_preset_due);
        assert_eq!(app.rule_deadline(t + Duration::from_secs(91)), None);
    }

    #[test]
    fn a_failed_stash_giving_way_clears_on_save_as_and_preset_select() {
        #[derive(Clone, Copy, Debug)]
        enum Action {
            SaveAs,
            Select,
        }
        for action in [Action::SaveAs, Action::Select] {
            let (mut app, _engine, dir) = started();
            select_output(&mut app, "Gaming");
            app.handle(&[UiAction::SavePresetAs("RulePreset".to_owned())]);
            app.settings.output_preset = "Music".to_owned();
            app.settings_dirty = true;
            rule(&mut app, &battlefield(), "RulePreset");
            let t = Instant::now();
            force(&mut app, Some(battlefield()), t);
            app.apps.last_auto_switch = None;
            app.handle(&[UiAction::SetEffect(Effect::Bass, 3.0)]);
            block_autosave(dir.path());
            // Nobody is wanted: giving way to the user's own cannot stash RulePreset either,
            // and because no rule is wanted the rule state ends at once.
            force(&mut app, None, t + Duration::from_millis(100));
            assert!(app.apps.rule_stash_failed, "{action:?}");
            assert_eq!(app.app_rule_in_force(), None, "{action:?}");
            assert_eq!(heard(&app), Some("RulePreset"), "{action:?}");
            std::fs::remove_file(dir.path().join("user").join("AutoSave")).expect("unblock");
            match action {
                Action::SaveAs => {
                    app.handle(&[UiAction::SavePresetAs("Kept".to_owned())]);
                    assert_eq!(app.settings().output_preset, "Kept");
                }
                Action::Select => select_output(&mut app, "Gaming"),
            }
            assert!(
                !app.apps.rule_stash_failed,
                "{action:?}: the ordinary operation clears the latch"
            );
        }
    }

    #[test]
    fn a_stale_stash_failure_clears_when_no_output_preset_is_modified() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Gaming"));
        // A latch left behind after its unsaved edits were already cleared clears itself on
        // the next automatic pass.
        app.apps.rule_stash_failed = true;
        app.tend_app_rule(t + Duration::from_secs(1));
        assert!(!app.apps.rule_stash_failed);
    }

    #[test]
    fn a_failed_load_latch_clears_on_a_successful_save() {
        let (mut app, _engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        rule(&mut app, &brave(), "Volume Boost");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        std::fs::remove_file(dir.path().join("factory").join("Volume Boost.fac"))
            .expect("remove Volume Boost");
        force(&mut app, Some(brave()), t + Duration::from_millis(100));
        assert_eq!(app.apps.rule_load_failed.as_deref(), Some("Volume Boost"));
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.rule_deadline(t + Duration::from_secs(1)), None);
        // Saving the preset under the missing name gives Brave's rule a preset that loads.
        app.handle(&[UiAction::SavePresetAs("Volume Boost".to_owned())]);
        assert!(
            app.apps.rule_load_failed.is_none(),
            "a successful save clears the latch"
        );
        app.poll_audio_at(t + Duration::from_secs(1));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.app_rule_in_force(), Some(&brave()));
    }

    #[test]
    fn status_own_preset_uses_the_actual_fallback_when_the_setting_is_empty_or_stale() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        let first = app.state.presets[0].name.clone();
        app.settings.output_preset = String::new();
        let doc = crate::commands::status_document(&app);
        let status = doc.output.app_rule.expect("output.app_rule");
        assert_eq!(status.own_preset, first, "empty setting falls back");
        assert_eq!(
            status.own_preset,
            app.user_own_output_preset().unwrap_or_default()
        );
        app.settings.output_preset = "Gone".to_owned();
        let doc = crate::commands::status_document(&app);
        let status = doc.output.app_rule.expect("output.app_rule");
        assert_eq!(status.own_preset, first, "stale setting falls back");
        assert_eq!(
            status.own_preset,
            app.user_own_output_preset().unwrap_or_default()
        );
        let report = crate::commands::status_report(&app);
        assert!(report.contains(&format!("own preset: {first}")), "{report}");
    }

    #[test]
    fn a_running_application_with_only_an_unused_input_rule_can_still_be_forgotten() {
        let (mut app, engine, _dir) = started();
        let by_name = key("", "Discord", "");
        app.set_app_preset(&by_name, IN, Some("Headset"))
            .expect("set");
        play(&mut app, &engine, vec![stream(1, IN, &discord())]);
        let row = app
            .app_rows()
            .into_iter()
            .find(|row| row.name == "Discord")
            .expect("Discord's row");
        assert_eq!(row.lanes.len(), 1, "one output combo on Windows");
        assert_eq!(row.lanes[0].direction, OUT);
        assert_eq!(row.lanes[0].preset, None);
        assert!(row.hidden_input_rule);
        assert!(row.can_forget(), "the hidden input rule gives the ✕ work");
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ForgetApp(row.app.clone()), &mut pane);
        assert_eq!(app.app_rules().preset_for(&by_name, IN), None);
        let row = app
            .app_rows()
            .into_iter()
            .find(|row| row.name == "Discord")
            .expect("still running, so still listed");
        assert!(!row.hidden_input_rule);
        assert!(!row.can_forget(), "nothing left to forget");
    }

    #[test]
    fn windows_app_routed_follows_the_rule_in_force_once() {
        let (mut app, _engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(
            routed_events(&app.drain_events()),
            [(battlefield(), OUT, Some("Gaming".to_owned()))]
        );
        // Repeated unchanged words and passes say nothing new.
        force(
            &mut app,
            Some(battlefield()),
            t + Duration::from_millis(100),
        );
        app.tend_app_rule(t + Duration::from_millis(200));
        assert!(routed_events(&app.drain_events()).is_empty());
        // A hand pick plays while the rule's own route stays the one in force.
        select_output(&mut app, "Volume Boost");
        assert!(routed_events(&app.drain_events()).is_empty());
        // Changing the rule's preset changes the route once; ending the rule clears it once.
        app.set_app_preset(&battlefield(), OUT, Some("Volume Boost"))
            .expect("rule");
        assert_eq!(
            routed_events(&app.drain_events()),
            [(battlefield(), OUT, Some("Volume Boost".to_owned()))]
        );
        force(&mut app, None, t + Duration::from_secs(1));
        assert_eq!(
            routed_events(&app.drain_events()),
            [(battlefield(), OUT, None)]
        );
        assert!(routed_events(&app.drain_events()).is_empty());
    }

    #[test]
    fn a_rule_key_renamed_to_its_description_keeps_the_override_and_deadline_clear() {
        let (mut app, engine, _dir) = started();
        let old = fallback();
        let new = battlefield();
        rule(&mut app, &new, "Gaming");
        let t = Instant::now();
        force(&mut app, Some(old.clone()), t);
        assert_eq!(app.app_rule_in_force(), Some(&old));
        assert_eq!(heard(&app), Some("Gaming"));
        select_output(&mut app, "Volume Boost");
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        let params_before = engine.params().expect("published");
        let publications_before = engine.publications();
        force(&mut app, Some(new.clone()), t + Duration::from_millis(100));
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.app_rule_in_force(), Some(&new));
        assert_eq!(app.app_rule_preset(), Some("Gaming"));
        assert_eq!(app.state.rule_app, None, "a hand pick shows the plain name");
        assert_eq!(
            engine.params(),
            Some(params_before),
            "no switch happens on the key's metadata"
        );
        assert_eq!(
            engine.publications(),
            publications_before,
            "no parameters are published"
        );
        assert_eq!(
            app.rule_deadline(t + Duration::from_millis(200)),
            None,
            "no switch or glide is pending"
        );
        let tray = app.tray_state();
        assert_eq!(tray.rule_app, None);
        assert!(
            !tray.tooltip().contains('\u{00b7}'),
            "plain override label: {}",
            tray.tooltip()
        );
        let doc = crate::commands::status_document(&app);
        let status = doc.output.app_rule.expect("the rule stays in force");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.binary, "bf6.exe");
        assert_eq!(status.preset, "Gaming");
        assert_eq!(doc.output.preset.as_deref(), Some("Volume Boost"));
        // Repeated automatic passes do not switch or drop the override.
        app.tend_app_rule(t + Duration::from_secs(5));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
    }

    #[test]
    fn a_fallback_name_adopts_the_files_description_and_saves_the_store() {
        let (mut app, engine, dir) = started();
        let file = dir.path().join("apps.toml");
        app.use_app_rules_file_for_tests(file.clone());
        play(&mut app, &engine, vec![stream(1, OUT, &fallback())]);
        assert_eq!(app.app_rules().apps.len(), 1);
        assert_eq!(app.app_rules().apps[0].key.name, "bf6");
        assert!(
            std::fs::read_to_string(&file)
                .expect("apps.toml")
                .contains("name = \"bf6\"")
        );
        // The user chooses the preset for the program by its program name while it still has
        // the fallback name; it is kept when the description arrives.
        let outcome = run_line(&mut app, &["--app-preset=bf6.exe=Gaming"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(app.app_rules().preset_for(&fallback(), OUT), Some("Gaming"));
        let _ = engine.take_sent();
        play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
        assert_eq!(app.app_rules().apps.len(), 1, "the same rule");
        assert_eq!(app.app_rules().apps[0].key.name, "Battlefield 6");
        assert_eq!(app.app_rules().apps[0].key.binary, "bf6.exe");
        assert_eq!(
            app.app_rules().preset_for(&battlefield(), OUT),
            Some("Gaming")
        );
        let saved = std::fs::read_to_string(&file).expect("apps.toml");
        assert!(saved.contains("name = \"Battlefield 6\""), "{saved}");
        assert!(!saved.contains("name = \"bf6\""), "{saved}");
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.apps.len(), 1);
        assert_eq!(doc.apps[0].name, "Battlefield 6");
        assert_eq!(doc.apps[0].output_preset.as_deref(), Some("Gaming"));
        assert!(doc.apps[0].running);
        let listing = run_line(&mut app, &["--list-apps", "--json"]);
        let json: serde_json::Value = serde_json::from_str(&listing.stdout).expect("JSON");
        assert_eq!(json["apps"][0]["name"], "Battlefield 6");
        assert_eq!(json["apps"][0]["output_preset"], "Gaming");
        let routes = engine.take_sent();
        assert!(
            routes.iter().any(|message| match message {
                UiToAudio::SetAppRoutes(routes) => routes.iter().any(|route| {
                    route.app.name == "Battlefield 6"
                        && route.app.binary == "bf6.exe"
                        && route.direction == OUT
                        && route.preset == "Gaming"
                }),
                _ => false,
            }),
            "the engine was given the renamed rule: {routes:?}"
        );
    }

    #[test]
    fn a_name_only_rule_before_launch_is_not_shadowed_and_is_never_narrowed() {
        let (mut app, engine, dir) = started();
        let file = dir.path().join("apps.toml");
        app.use_app_rules_file_for_tests(file.clone());
        // Cold start: --app-preset "Battlefield 6=Gaming" is held until the first streams.
        app.hold_app_presets();
        let outcome = run_line(&mut app, &["--app-preset=Battlefield 6=Gaming"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert!(app.app_rules().apps.is_empty(), "held until streams arrive");
        // First report: the program's fallback name before its FileDescription arrives; the
        // held choice is released for the name the user wrote.
        play(&mut app, &engine, vec![stream(1, OUT, &fallback())]);
        assert_eq!(app.app_rules().apps.len(), 2, "{:?}", app.app_rules().apps);
        // The description arrives: the provisional fallback rule is dropped, not left shadowing
        // the name-only rule, and the name-only rule keeps its own shape.
        play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
        assert_eq!(app.app_rules().apps.len(), 1, "{:?}", app.app_rules().apps);
        let rule = &app.app_rules().apps[0];
        assert_eq!(rule.key.name, "Battlefield 6");
        assert_eq!(rule.key.binary, "", "a name-only rule is not narrowed");
        assert_eq!(rule.output_preset, "Gaming");
        let saved = std::fs::read_to_string(&file).expect("apps.toml");
        assert!(
            !saved.contains("bf6.exe"),
            "no provisional rule persisted: {saved}"
        );
        assert!(saved.contains("name = \"Battlefield 6\""), "{saved}");
        assert!(saved.contains("output_preset = \"Gaming\""), "{saved}");
        // The engine's word applies the held choice through the name-only rule.
        force(&mut app, Some(battlefield()), Instant::now());
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.settings().output_preset, "Music");
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.apps.len(), 1);
        assert_eq!(doc.apps[0].name, "Battlefield 6");
        assert_eq!(doc.apps[0].binary, "");
        assert_eq!(doc.apps[0].output_preset.as_deref(), Some("Gaming"));
        assert!(doc.apps[0].running);
        assert_eq!(
            doc.output.app_rule.as_ref().map(|r| r.preset.as_str()),
            Some("Gaming")
        );
        let listing = run_line(&mut app, &["--list-apps", "--json"]);
        let json: serde_json::Value = serde_json::from_str(&listing.stdout).expect("JSON");
        assert_eq!(json["apps"][0]["name"], "Battlefield 6");
        assert_eq!(json["apps"][0]["binary"], "");
        assert_eq!(json["apps"][0]["output_preset"], "Gaming");
    }

    #[test]
    fn detaching_the_output_lane_ends_the_rule_and_override_at_once_and_reattach_applies_it() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        select_output(&mut app, "Volume Boost");
        app.set_rule_control_held(true, t);
        app.set_preset_dialog_open(true, t);
        app.set_window_focused(true);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
        app.note_window_input(t);
        let _ = engine.take_sent();
        app.handle(&[UiAction::DetachOutput]);
        assert!(app.apps.glide.is_none());
        assert_eq!(heard(&app), Some("Music"), "own preset back at once");
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.app_rule_wanted(), None);
        assert_eq!(app.state.rule_app, None);
        assert_eq!(app.tray_state().rule_app, None);
        assert_eq!(app.settings().output_preset, "Music");
        let doc = crate::commands::status_document(&app);
        assert!(doc.output.app_rule.is_none());
        assert_eq!(doc.output.preset.as_deref(), Some("Music"));
        assert_eq!(doc.preset, "Music");
        assert!(
            engine
                .take_sent()
                .iter()
                .any(|message| matches!(message, UiToAudio::DetachLane(OUT))),
            "the lane was detached"
        );
        // A stale AppInForce(Some) from before the detach is ignored while the lane is off.
        force(&mut app, Some(battlefield()), t + Duration::from_millis(50));
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        // Reattach and let the engine say who is in force again: the rule applies anew.
        app.settings.set_lane_enabled(OUT, true);
        app.settings_dirty = true;
        app.set_rule_control_held(false, t);
        app.set_preset_dialog_open(false, t);
        app.set_window_focused(false);
        let later = t + Duration::from_secs(120);
        force(&mut app, Some(battlefield()), later);
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.app_rule_in_force(), Some(&battlefield()));
    }

    #[test]
    fn status_under_a_rule_keeps_the_top_level_preset_clean_and_reports_the_rule_route() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
        assert!(
            app.app_streams()
                .first()
                .is_some_and(|stream| stream.route.is_none()),
            "Windows streams carry route: None"
        );
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(app.state.preset_label(), "Gaming \u{00b7} Battlefield 6");
        let doc = crate::commands::status_document(&app);
        assert_eq!(
            doc.preset, "Gaming",
            "top-level preset stays the plain name"
        );
        assert_eq!(doc.output.preset.as_deref(), Some("Gaming"));
        let status = doc.output.app_rule.as_ref().expect("output.app_rule");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.binary, "bf6.exe");
        assert_eq!(status.preset, "Gaming");
        assert_eq!(status.own_preset, "Music");
        let apps = &doc.apps;
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Battlefield 6");
        assert_eq!(apps[0].output_preset.as_deref(), Some("Gaming"));
        assert_eq!(apps[0].routed.output.as_deref(), Some("Gaming"));
        assert_eq!(apps[0].routed.input, None);
        let report = crate::commands::status_report(&app);
        assert!(report.contains("preset: Gaming\n"), "{report}");
        assert!(
            !report.contains("Gaming \u{00b7} Battlefield 6\n"),
            "{report}"
        );
        assert!(
            report.contains("app rule: Gaming, for Battlefield 6 (own preset: Music)"),
            "{report}"
        );

        // A hand pick over the rule plays as the heard preset, while routed.output still names
        // the rule's own preset — the Windows meaning of app_routed.
        select_output(&mut app, "Volume Boost");
        assert_eq!(app.state.preset_label(), "Volume Boost");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 4.0)]);
        assert_eq!(app.state.preset_label(), "Volume Boost*");
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.preset, "Volume Boost*");
        assert!(!doc.preset.contains('\u{00b7}'));
        assert_eq!(doc.selected_preset.as_deref(), Some("Volume Boost"));
        assert_eq!(doc.output.preset.as_deref(), Some("Volume Boost"));
        let status = doc.output.app_rule.as_ref().expect("rule stays in force");
        assert_eq!(status.preset, "Gaming", "the rule's own preset stays named");
        assert_eq!(doc.apps[0].routed.output.as_deref(), Some("Gaming"));
        let report = crate::commands::status_report(&app);
        assert!(report.contains("preset: Volume Boost*\n"), "{report}");
        assert!(report.contains("app rule: Gaming, for Battlefield 6 (own preset: Music)"));
        let listing = run_line(&mut app, &["--list-apps", "--json"]);
        let json: serde_json::Value = serde_json::from_str(&listing.stdout).expect("JSON");
        assert_eq!(json["apps"][0]["routed"]["output"], "Gaming");
        assert_eq!(json["apps"][0]["running"], true);
    }

    #[test]
    fn rule_actions_leave_the_users_own_preset_and_device_configs_alone() {
        let (mut app, engine, _dir) = started();
        with_raid(&mut app);
        app.settings.output_preset = "Music".to_owned();
        app.settings_dirty = true;
        rule(&mut app, &battlefield(), "Raid");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        let configs_before = app.settings().device_configs.clone();
        assert!(configs_before.is_empty());
        // Picks, edits, save/undo/reset and command-line preset commands under the rule.
        select_output(&mut app, "Volume Boost");
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SetBandGain(0, 5.0)]);
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SavePresetAs("RuleCopy".to_owned())]);
        assert_eq!(heard(&app), Some("RuleCopy"));
        assert_eq!(app.app_rule_override(), Some("RuleCopy"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 5.0)]);
        assert!(app.undo_preset_changes_opened_for(OUT, "RuleCopy"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
        assert_eq!(heard(&app), Some("RuleCopy"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        let _ = engine.take_sent();
        let outcome = run_line(&mut app, &["--preset=Raid"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(
            app.app_rule_override(),
            None,
            "picking the rule's preset ends the pick"
        );
        assert_eq!(heard(&app), Some("Raid"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        app.apps.last_auto_switch =
            Some((Instant::now() - Duration::from_secs(4), "Raid".to_owned()));
        let outcome = run_line(&mut app, &["--undo_preset"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(outcome.stdout, "Raid");
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        app.apps.last_auto_switch =
            Some((Instant::now() - Duration::from_secs(4), "Raid".to_owned()));
        let outcome = run_line(&mut app, &["--overwrite_preset"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(outcome.stdout, "Raid");
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(app.settings().device_configs, configs_before);
        // Deleting the override resumes the rule's preset, without adopting the own preset.
        assert_eq!(app.app_rule_override(), None);
    }

    #[test]
    fn a_pick_during_a_glide_ends_it_at_its_target_and_plays_the_pick() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some());
        app.advance_glide(t + Duration::from_millis(300));
        let mid = engine.params().expect("published").effect(Effect::Bass);
        assert!(mid > 0.05 && mid < 0.5, "mid-glide: {mid}");
        select_output(&mut app, "Volume Boost");
        assert!(app.apps.glide.is_none());
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        assert_eq!(app.settings().output_preset, "Music");
        assert_eq!(
            engine.params().expect("published"),
            app.played_params(),
            "the picked preset's snapshot is what the engine runs"
        );
        let boost = engine
            .params()
            .expect("published")
            .effect(Effect::DynamicBoost);
        assert!(
            (boost - app.played_params().effect(Effect::DynamicBoost)).abs() < 1e-6,
            "Volume Boost's effect: {boost}"
        );
        assert!(boost > 0.5, "Volume Boost's Dynamic Boost is on: {boost}");
    }

    #[test]
    fn a_device_preference_set_under_a_rule_becomes_the_own_preset_silently() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Gaming"));
        app.settings.remember_device_preset(
            "dev.headphones",
            "Headphones",
            "Volume Boost",
            "headphone",
            OUT,
        );
        let publications = engine.publications();
        app.bring_back_device_preset(OUT, "dev.headphones");
        assert_eq!(
            heard(&app),
            Some("Gaming"),
            "the rule stays in force; the device preset is not heard"
        );
        assert_eq!(app.app_rule_preset(), Some("Gaming"));
        assert_eq!(app.settings().output_preset, "Volume Boost");
        assert_eq!(
            app.settings().preset_for_device("dev.headphones", OUT),
            Some("Volume Boost")
        );
        assert_eq!(engine.publications(), publications, "nothing is published");
        // When the rule gives way, the device's preset (now the own preset) is what plays.
        let _ = engine.take_sent();
        force(&mut app, None, t + Duration::from_secs(1));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.app_rule_in_force(), None);
    }

    #[test]
    fn a_rule_preset_that_is_missing_keeps_the_users_own_and_says_so_once() {
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.apps.rules.apps[0].output_preset = "NotThere".to_owned();
        app.app_presets_changed();
        let t = Instant::now();
        play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
        let notices = engine.take_sent();
        let _ = notices;
        force(&mut app, Some(battlefield()), t);
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        assert!(
            app.state
                .notification
                .as_deref()
                .is_some_and(|notice| notice.contains("NotThere") && notice.contains("follow")),
            "{:?}",
            app.state.notification
        );
        // A second report says it once a session, not every tick.
        app.state.notification = None;
        play(&mut app, &engine, vec![stream(1, OUT, &battlefield())]);
        assert_eq!(app.state.notification, None);
    }

    #[test]
    fn streams_renaming_a_provisional_rule_keep_the_override_and_update_the_rule_in_force() {
        let (mut app, engine, _dir) = started();
        let old = fallback();
        let new = battlefield();
        rule(&mut app, &old, "Gaming");
        let t = Instant::now();
        force(&mut app, Some(old.clone()), t);
        assert_eq!(heard(&app), Some("Gaming"));
        assert_eq!(app.app_rule_in_force(), Some(&old));
        select_output(&mut app, "Volume Boost");
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        let params_before = engine.params().expect("published");
        let publications_before = engine.publications();

        // The names worker answers: the rule's key adopts the description, and the rule wanted,
        // the rule in force and the window follow it without resetting the override.
        play(&mut app, &engine, vec![stream(1, OUT, &new)]);
        assert_eq!(app.app_rules().apps.len(), 1);
        assert_eq!(app.app_rules().apps[0].key.binary, "bf6.exe");
        assert_eq!(app.app_rules().apps[0].key.name, "Battlefield 6");
        assert_eq!(app.app_rules().apps[0].output_preset, "Gaming");
        assert_eq!(app.app_rule_wanted(), Some(&new));
        assert_eq!(app.app_rule_in_force(), Some(&new));
        assert_eq!(app.app_rule_override(), Some("Volume Boost"));
        assert_eq!(heard(&app), Some("Volume Boost"));
        assert_eq!(app.state.rule_app, None, "a hand pick shows the plain name");
        assert_eq!(
            engine.params(),
            Some(params_before),
            "no parameters re-published"
        );
        assert_eq!(engine.publications(), publications_before);
        assert_eq!(app.rule_deadline(t + Duration::from_secs(5)), None);
        let doc = crate::commands::status_document(&app);
        let status = doc.output.app_rule.expect("the rule in force");
        assert_eq!(status.app, "Battlefield 6");
        assert_eq!(status.preset, "Gaming");
        assert_eq!(doc.output.preset.as_deref(), Some("Volume Boost"));
        assert_eq!(doc.apps[0].name, "Battlefield 6");
        assert_eq!(doc.apps[0].routed.output.as_deref(), Some("Gaming"));
        assert_eq!(app.tray_state().rule_app, None);
    }

    #[test]
    fn detaching_mid_glide_lands_own_preset_and_a_failed_stash_keeps_the_old_glide() {
        // A successful detach from the middle of a glide goes straight to the user's own preset.
        let (mut app, engine, _dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        assert!(app.apps.glide.is_some());
        app.advance_glide(t + Duration::from_millis(250));
        let mid = engine.params().expect("published").effect(Effect::Bass);
        assert!(mid > 0.05 && mid < 0.5, "mid-glide: {mid}");
        let input_before = *app.input_params();
        app.handle(&[UiAction::DetachOutput]);
        assert!(app.apps.glide.is_none(), "no glide survives the detach");
        assert_eq!(heard(&app), Some("Music"));
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.app_rule_wanted(), None);
        assert!(
            engine
                .params()
                .expect("published")
                .effect(Effect::Bass)
                .abs()
                < 0.05,
            "the engine landed on the user's own preset: {:?}",
            engine.params().expect("published").effect(Effect::Bass)
        );
        assert_eq!(engine.input_params().expect("published"), input_before);

        // A failed stash during the detach keeps the old glide, which still lands on its target
        // rather than stranding an intermediate snapshot.
        let (mut app, engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        app.state.output_active = true;
        app.state.audio_active = true;
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        app.advance_glide(t + Duration::from_millis(250));
        let selected = app.state.selected_preset.expect("Gaming selected");
        app.state.presets[selected].modified = true;
        block_autosave(dir.path());
        app.handle(&[UiAction::DetachOutput]);
        assert!(app.apps.rule_stash_failed);
        assert!(app.apps.glide.is_some(), "the old glide is still in place");
        assert_eq!(app.app_rule_in_force(), None);
        assert_eq!(app.app_rule_override(), None);
        assert_eq!(app.app_rule_wanted(), None);
        app.advance_glide(t + Duration::from_secs(1));
        let end = engine.params().expect("published").effect(Effect::Bass);
        assert!(
            (end - 0.6).abs() < 0.02,
            "the old glide lands on its target, not an intermediate: {end}"
        );
        assert!(app.apps.glide.is_none());
    }

    #[test]
    fn every_preset_action_under_a_rule_leaves_the_own_preset_and_device_configs_alone() {
        type Case = (&'static str, fn(&mut App, &mut FakeEngine));
        fn forced_rule_app() -> (App, FakeEngine, tempfile::TempDir) {
            let (mut app, engine, dir) = started();
            app.handle(&[UiAction::SetEditDirection(OUT)]);
            // A user preset "Mine" for the rule to run, and the user's own "Music" kept distinct.
            app.handle(&[UiAction::SavePresetAs("Mine".to_owned())]);
            app.settings.output_preset = "Music".to_owned();
            app.settings_dirty = true;
            app.settings.remember_device_preset(
                "dev.speakers",
                "Speakers",
                "Volume Boost",
                "speaker",
                OUT,
            );
            rule(&mut app, &battlefield(), "Mine");
            let t = Instant::now();
            force(&mut app, Some(battlefield()), t);
            assert_eq!(heard(&app), Some("Mine"));
            app.apps.last_auto_switch = None;
            (app, engine, dir)
        }
        fn edit_session(app: &mut App, _engine: &mut FakeEngine) {
            app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        }
        fn pick_volume_boost(app: &mut App, _engine: &mut FakeEngine) {
            let at = app
                .state
                .presets
                .iter()
                .position(|preset| preset.name == "Volume Boost")
                .expect("Volume Boost is listed");
            app.handle(&[UiAction::SelectPreset(at)]);
        }
        let cases: Vec<Case> = vec![
            ("set effect", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
            }),
            ("set band gain", |app, _| {
                app.handle(&[UiAction::SetBandGain(0, 5.0)]);
            }),
            ("set eq on", |app, _| {
                app.handle(&[UiAction::SetEqEnabled(false)]);
            }),
            ("set band count", |app, _| {
                app.handle(&[UiAction::SetBandCount(15)]);
            }),
            ("set filter q", |app, _| {
                app.handle(&[UiAction::SetFilterQ(2.0)]);
            }),
            ("set master gain", |app, _| {
                app.handle(&[UiAction::SetMasterGain(4.0)]);
            }),
            ("set balance", |app, _| {
                app.handle(&[UiAction::SetBalance(2.0)]);
            }),
            ("set volume leveling", |app, _| {
                app.handle(&[UiAction::SetVolumeLeveling(2.5)]);
            }),
            ("restore defaults", |app, _| {
                app.handle(&[UiAction::RestoreDefaults]);
            }),
            ("select preset", pick_volume_boost),
            ("save as new", |app, _| {
                app.handle(&[UiAction::SavePresetAs("RulePick".to_owned())]);
            }),
            ("overwrite", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
                app.handle(&[UiAction::SavePreset]);
            }),
            ("undo", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
                app.handle(&[UiAction::UndoPresetChanges]);
            }),
            ("undo offered for", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
                app.handle(&[UiAction::UndoPresetChangesFor {
                    direction: OUT,
                    name: "Mine".to_owned(),
                }]);
            }),
            ("delete", |app, _| {
                app.handle(&[UiAction::DeletePreset]);
            }),
            ("reset (settings)", |app, _| {
                let mut pane = app.settings_state();
                app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
            }),
            ("cli preset", |app, _| {
                let outcome = run_line(app, &["--preset=Volume Boost"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli save as", |app, _| {
                let outcome = run_line(app, &["--save_preset=RuleCopy"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli overwrite", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
                let outcome = run_line(app, &["--overwrite_preset"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli undo", |app, _| {
                app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
                let outcome = run_line(app, &["--undo_preset"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli rename", |app, _| {
                let outcome = run_line(app, &["--rename_preset=Mine2"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli delete", |app, _| {
                let outcome = run_line(app, &["--delete_preset"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli next preset", |app, _| {
                let outcome = run_line(app, &["--next-preset"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("cli previous preset", |app, _| {
                let outcome = run_line(app, &["--prev-preset"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
            ("edit then save via command line", |app, engine| {
                edit_session(app, engine);
                let outcome = run_line(app, &["--save_preset=Edited"]);
                assert!(!outcome.failed, "{}", outcome.stderr);
            }),
        ];
        for (name, action) in cases {
            let (mut app, mut engine, _dir) = forced_rule_app();
            let own_before = app.settings().output_preset.clone();
            let configs_before = app.settings().device_configs.clone();
            assert_eq!(own_before, "Music", "{name}: setup own preset");
            assert!(
                configs_before
                    .iter()
                    .any(|config| config.preset == "Volume Boost"),
                "{name}: setup device config"
            );
            action(&mut app, &mut engine);
            assert_eq!(
                app.settings().output_preset,
                own_before,
                "{name}: output_preset changed"
            );
            assert_eq!(
                app.settings().device_configs,
                configs_before,
                "{name}: device_configs changed"
            );
        }
    }

    #[test]
    fn startup_and_exit_after_a_rule_and_override_use_the_users_own_preset() {
        let (mut app, _engine, dir) = started();
        rule(&mut app, &battlefield(), "Gaming");
        let t = Instant::now();
        force(&mut app, Some(battlefield()), t);
        select_output(&mut app, "Volume Boost");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        assert_eq!(app.settings().output_preset, "Music");

        // Killed while the rule and the hand pick were in force: the settings crossfx would have
        // written still name the user's own preset, and the next start loads it.
        let settings = app.settings().clone();
        let engine = FakeEngine::new();
        let restarted_kill = App::start_for_tests(
            settings,
            music_presets(dir.path()),
            voice_presets(dir.path()),
            &engine,
        );
        assert_eq!(
            restarted_kill.lane_preset(OUT).map(|(name, _)| name),
            Some("Music")
        );
        assert_eq!(restarted_kill.settings().output_preset, "Music");

        // A clean exit stashes the edits of the preset heard, saves the rules and leaves the
        // user's own preset alone; the next start still loads the user's own preset.
        app.save_app_rules_on_exit();
        app.shutdown();
        assert_eq!(app.settings().output_preset, "Music");
        let settings = app.settings().clone();
        let engine = FakeEngine::new();
        let restarted = App::start_for_tests(
            settings,
            music_presets(dir.path()),
            voice_presets(dir.path()),
            &engine,
        );
        assert_eq!(
            restarted.lane_preset(OUT).map(|(name, _)| name),
            Some("Music")
        );
        assert_eq!(restarted.settings().output_preset, "Music");
    }
}
