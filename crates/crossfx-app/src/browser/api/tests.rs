//! The routes and the state (design §8.1, "server"), on a fake clock and with no socket.

use super::*;
use crate::browser::http;
use crate::browser::script::SCRIPT_REV;

/// The port the core believes it is bound to (nothing is bound here).
const PORT: u16 = 40_000;
const NONCE: &str = "00112233445566778899aabbccddeeff";
const OTHER_NONCE: &str = "ffeeddccbbaa99887766554433221100";
const DAY: u32 = 20_415;

struct Rig {
    core: Core,
    secrets: Secrets,
}

fn rig() -> Rig {
    rig_with(ManagerStatus::Unchecked)
}

fn rig_with(scriptcat: ManagerStatus) -> Rig {
    let secrets = Secrets::generate().unwrap();
    let core = Core::new(CoreSetup {
        instance: "0123456789abcdef".to_owned(),
        secrets: secrets.clone(),
        port: PORT,
        ports: vec![27463, 21463, 23463, 25463],
        scriptcat,
        sites: SiteLists::current(),
        script_seen: 0,
        last_seen_day: None,
    });
    Rig { core, secrets }
}

fn english(key: &str) -> String {
    key.to_owned()
}

impl Rig {
    /// `GET target` with these headers (the `Host` of the bound port unless one is given).
    fn get(&mut self, now: u64, target: &str, headers: &[(&str, &str)]) -> Response {
        let mut head = format!("GET {target} HTTP/1.1\r\n");
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("host"))
        {
            head.push_str(&format!("Host: 127.0.0.1:{PORT}\r\n"));
        }
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let request = http::parse(head.as_bytes()).expect("a valid request");
        let cx = Context {
            now_ms: now,
            day: DAY,
            language: "en",
            tr: &english,
        };
        self.core.handle(&request, &cx)
    }

    /// An API request with the right key.
    fn api(&mut self, now: u64, target: &str) -> Response {
        let key = self.secrets.key().to_owned();
        self.get(now, target, &[("X-CrossFX-Key", &key)])
    }

    /// One frame's poll.
    fn poll(&mut self, now: u64, frame: &str, v: u64, p: u16, r: u16, q: u16) -> Response {
        let instance = self.core.instance().to_owned();
        let target = format!(
            "/v1/state?c={frame}&v={v}&i={instance}&m={p}&p={p}&r={r}&q={q}&x=0&t=1&h=tampermonkey\
             &e=chromium&j=0&w=page&o=0&s=1&d=0&k=1"
        );
        self.api(now, &target)
    }

    fn slowed_reverb(&mut self, now: u64, available: bool) {
        let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
        self.core.publish(
            Snapshot {
                mode: SpeedMode::SlowedReverb,
                rate: Some(0.85),
                reverb: Some(ReverbParams::new(50, &tuning)),
                crossfx_available: available,
                ..Snapshot::normal()
            },
            now,
        );
    }
}

fn json(response: &Response) -> serde_json::Value {
    assert_eq!(response.status, 200, "{response:?}");
    serde_json::from_slice(&response.body).expect("JSON")
}

fn proof(response: &Response) -> Option<&str> {
    response.header_value("X-CrossFX-Proof")
}

// ------------------------------------------------------------------------------- the checks

#[test]
fn the_host_check_comes_first_and_answers_421() {
    let mut rig = rig();
    let key = rig.secrets.key().to_owned();
    for host in [
        "localhost:40000",
        "127.0.0.1:27463",
        "127.0.0.1",
        "evil.example:40000",
        "[::1]:40000",
        "127.0.0.2:40000",
    ] {
        let response = rig.get(
            0,
            "/v1/hello",
            &[
                ("Host", host),
                ("X-CrossFX-Key", &key),
                ("Sec-Fetch-Site", "cross-site"),
            ],
        );
        assert_eq!(response.status, 421, "{host}");
        assert!(response.body.is_empty() && proof(&response).is_none());
    }
    // Before Fetch Metadata too: a cross-site landing request with a bad host is a 421.
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Check, 0);
    let response = rig.get(
        0,
        &format!("/install/{NONCE}/"),
        &[
            ("Host", "rebind.example:40000"),
            ("Sec-Fetch-Site", "cross-site"),
        ],
    );
    assert_eq!(response.status, 421);
}

#[test]
fn fetch_metadata_refuses_only_when_present_and_only_where_it_should() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Check, 0);
    let landing = format!("/install/{NONCE}/");
    let page_js = format!("/install/{NONCE}/page.js");
    let seen = format!("/install/{NONCE}/seen");
    let script = format!("/install/{NONCE}/crossfx.user.js");
    // Absent: everything passes.
    for path in [&landing, &page_js, &seen, &script] {
        assert_eq!(rig.get(1, path, &[]).status, 200, "{path}");
    }
    // A cross-site or same-site request for the page, its script or seen.
    for site in ["cross-site", "same-site"] {
        for path in [&landing, &page_js, &seen] {
            let response = rig.get(1, path, &[("Sec-Fetch-Site", site)]);
            assert_eq!(response.status, 403, "{path} {site}");
            assert!(response.body.is_empty());
        }
        // Not checked on the install script: the manager fetches it from its own context.
        assert_eq!(rig.get(1, &script, &[("Sec-Fetch-Site", site)]).status, 200);
    }
    for site in ["none", "same-origin"] {
        for path in [&landing, &page_js, &seen] {
            assert_eq!(rig.get(1, path, &[("Sec-Fetch-Site", site)]).status, 200);
        }
    }
    // No inclusion and no framing of the page or the script.
    for dest in [
        "script",
        "style",
        "worker",
        "sharedworker",
        "serviceworker",
        "iframe",
        "frame",
        "object",
        "embed",
        "image",
    ] {
        for path in [&landing, &script] {
            let response = rig.get(1, path, &[("Sec-Fetch-Dest", dest)]);
            assert_eq!(response.status, 403, "{path} {dest}");
        }
    }
    for dest in ["document", "empty"] {
        for path in [&landing, &script] {
            assert_eq!(rig.get(1, path, &[("Sec-Fetch-Dest", dest)]).status, 200);
        }
    }
    // page.js is loaded as a script by the page itself.
    assert_eq!(
        rig.get(1, &page_js, &[("Sec-Fetch-Dest", "script")]).status,
        200
    );
    // The API is never refused for Fetch Metadata, only counted.
    for site in ["cross-site", "same-site", "none", "same-origin"] {
        let key = rig.secrets.key().to_owned();
        let response = rig.get(
            1,
            "/v1/hello",
            &[("X-CrossFX-Key", &key), ("Sec-Fetch-Site", site)],
        );
        assert_eq!(response.status, 200, "{site}");
    }
    rig.api(1, "/v1/hello");
    let status = rig.core.status(1, DAY);
    assert_eq!(
        status.fetch_site,
        FetchSites {
            absent: 1,
            none: 1,
            same_origin: 1,
            same_site: 1,
            cross_site: 1
        }
    );
}

#[test]
fn fetch_metadata_is_checked_before_the_secret() {
    let mut rig = rig();
    // A dead link asked for cross-site is refused by Fetch Metadata, not answered as expired.
    let response = rig.get(
        0,
        &format!("/install/{OTHER_NONCE}/"),
        &[("Sec-Fetch-Site", "cross-site")],
    );
    assert_eq!(response.status, 403);
}

#[test]
fn the_origin_never_refuses_and_is_counted_by_kind() {
    let mut rig = rig();
    let key = rig.secrets.key().to_owned();
    for origin in [
        "https://evil.example",
        "http://127.0.0.1:40000",
        "null",
        "chrome-extension://dhdgffkkebhmkfjojejmpbldmpobfkfo",
        "moz-extension://5b5e3c0a",
    ] {
        let response = rig.get(
            0,
            "/v1/hello",
            &[("X-CrossFX-Key", &key), ("Origin", origin)],
        );
        assert_eq!(response.status, 200, "{origin}");
    }
    rig.get(0, "/v1/hello", &[("X-CrossFX-Key", &key)]);
    // Counted on every path, unknown ones too.
    rig.get(0, "/favicon.ico", &[("Origin", "https://evil.example")]);
    let origins = rig.core.status(0, DAY).origins;
    assert_eq!(
        origins,
        Origins {
            absent: 1,
            extension: 2,
            web: 3,
            null: 1
        }
    );
}

#[test]
fn a_missing_or_wrong_key_is_the_same_empty_404_as_an_unknown_path() {
    let mut rig = rig();
    let unknown = rig.get(0, "/v1/nothing", &[]);
    assert_eq!(unknown.status, 404);
    for headers in [
        vec![],
        vec![("X-CrossFX-Key", "0123456789abcdef0123456789abcdef")],
        vec![("X-CrossFX-Key", "")],
    ] {
        for path in ["/v1/hello", "/v1/state?c=a"] {
            let response = rig.get(0, path, &headers);
            assert_eq!(response, unknown, "{path} {headers:?}");
        }
    }
    // The key is never answered under another name.
    let key = rig.secrets.key().to_owned();
    assert_eq!(rig.get(0, &format!("/v1/{key}"), &[]), unknown);
    assert_eq!(rig.get(0, "/", &[]), unknown);
}

// ------------------------------------------------------------------------------- the API

#[test]
fn hello_says_who_answers_with_the_proof() {
    let mut rig = rig();
    let response = rig.api(0, "/v1/hello?c=abc&s=1&h=tampermonkey");
    assert_eq!(proof(&response), Some(rig.secrets.proof()));
    let body = json(&response);
    assert_eq!(body["app"], "CrossFX");
    assert_eq!(body["api"], 1);
    assert_eq!(body["script"], SCRIPT_REV);
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["instance"], "0123456789abcdef");
    // The newest revision and the day reach browser.toml.
    assert_eq!(rig.core.take_file_update(), Some((1, Some(DAY))));
    rig.api(0, "/v1/hello?s=1");
    assert_eq!(rig.core.take_file_update(), None);
}

#[test]
fn a_frame_gets_200_then_204_until_something_changes() {
    let mut rig = rig();
    let first = rig.api(0, "/v1/state?c=f1&v=0");
    assert_eq!(proof(&first), Some(rig.secrets.proof()));
    let body = json(&first);
    assert_eq!(body["app"], "CrossFX");
    assert_eq!(body["api"], 1);
    assert_eq!(body["mode"], "original");
    assert!(body["rate"].is_null());
    assert_eq!(body["poll_ms"], 500);
    assert!(body.get("reverb").is_none());
    // No `k`: the lists come along.
    assert_eq!(body["sites"]["rev"], 1);
    let version = body["version"].as_u64().unwrap();
    let current = format!("/v1/state?c=f1&v={version}&i=0123456789abcdef&k=1");
    let same = rig.api(1, &current);
    assert_eq!(same.status, 204);
    assert!(same.body.is_empty());
    assert_eq!(proof(&same), Some(rig.secrets.proof()));
    // Another instance, another version or another list revision is a 200.
    for target in [
        format!("/v1/state?c=f1&v={version}&i=fedcba9876543210&k=1"),
        format!("/v1/state?c=f1&v={}&i=0123456789abcdef&k=1", version - 1),
        format!("/v1/state?c=f1&v={version}&i=0123456789abcdef&k=0"),
        format!("/v1/state?c=f1&v={version}&k=1"),
    ] {
        assert_eq!(rig.api(2, &target).status, 200, "{target}");
    }
    // The lists only when `k` differs.
    let body = json(&rig.api(
        2,
        &format!("/v1/state?c=f1&v={}&i=0123456789abcdef&k=1", version - 1),
    ));
    assert!(body.get("sites").is_none());
    let body = json(&rig.api(
        2,
        &format!("/v1/state?c=f1&v={version}&i=0123456789abcdef&k=0"),
    ));
    assert_eq!(
        body["sites"]["hook"],
        serde_json::json!(["open.spotify.com", "soundcloud.com", "music.apple.com"])
    );
    assert_eq!(
        body["sites"]["guard"],
        serde_json::json!(["open.spotify.com", "music.apple.com"])
    );
    assert_eq!(body["sites"]["skip"], serde_json::json!([]));
}

#[test]
fn a_mode_is_served_with_its_rate_and_the_reverb_only_in_slowed_reverb() {
    let mut rig = rig();
    for (mode, rate) in [(SpeedMode::Slowed, 0.8), (SpeedMode::Speed, 1.3)] {
        rig.core.publish(
            Snapshot {
                mode,
                rate: Some(rate),
                reverb: Some(ReverbParams::new(
                    50,
                    &crossfx_core::reverb::HallTuning::DEFAULT,
                )),
                crossfx_available: true,
                ..Snapshot::normal()
            },
            0,
        );
        let body = json(&rig.api(0, "/v1/state?c=f1&v=0"));
        assert_eq!(body["mode"], mode.key());
        assert_eq!(body["rate"], rate);
        assert_eq!(body["preserves_pitch"], false);
        assert!(body.get("reverb").is_none(), "{mode:?}");
    }
    rig.slowed_reverb(1000, true);
    let body = json(&rig.api(1000, "/v1/state?c=f1&v=0"));
    assert_eq!(body["mode"], "slowed_reverb");
    assert_eq!(body["rate"], 0.85);
    let reverb = &body["reverb"];
    assert_eq!(reverb["algorithm"], "hall");
    assert_eq!(reverb["strength"], 50);
    assert_eq!(reverb["pre_ms"], 25.0);
    assert_eq!(reverb["hp_hz"], 180.0);
    assert_eq!(reverb["lp_hz"], 20000.0);
    assert_eq!(reverb["damp_hz"], 9198.0);
    assert_eq!(reverb["wet_db"], -4.0);
    assert_eq!(reverb["stereo_width"], 1.0);
    let rt60 = reverb["rt60_s"].as_f64().unwrap();
    assert!((2.3..=3.1).contains(&rt60), "{rt60}");
    assert_eq!(reverb["crossfx_available"], true);
    assert_eq!(reverb["crossfx_engaged"], false);
    // Normal: no rate, whatever the app sent.
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::Original,
            rate: Some(0.85),
            reverb: Some(ReverbParams::new(
                50,
                &crossfx_core::reverb::HallTuning::DEFAULT,
            )),
            crossfx_available: true,
            ..Snapshot::normal()
        },
        2000,
    );
    let body = json(&rig.api(2000, "/v1/state?c=f1&v=0"));
    assert_eq!(body["mode"], "original");
    assert!(body["rate"].is_null());
    assert!(body.get("reverb").is_none());
}

#[test]
fn a_custom_reverb_config_is_served_as_its_resolved_rounded_parameters() {
    let config = crossfx_core::ReverbConfig {
        rt60_s: 2.25,
        pre_delay_ms: 12.3,
        damping_hz: 10_500.0,
        hp_hz: 220.0,
        lp_hz: 15_000.0,
        stereo_width: 1.25,
        ..crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Plate)
    };
    let params = ReverbParams::from_resolved(&config.resolve(70));
    assert_eq!(params.algorithm, "plate");
    assert_eq!(params.strength, 70);
    assert_eq!(params.rt60_s, 2.25);
    assert_eq!(params.pre_ms, 12.3);
    assert_eq!(params.damp_hz, 10_500.0);
    assert_eq!(params.hp_hz, 220.0);
    assert_eq!(params.lp_hz, 15_000.0);
    assert_eq!(params.stereo_width, 1.25);
    assert_eq!(params.wet_db, -2.5);
}

#[test]
fn the_served_rate_is_clamped_and_the_strength_follows_the_mapping() {
    let mut rig = rig();
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::Speed,
            rate: Some(7.0),
            reverb: None,
            crossfx_available: true,
            ..Snapshot::normal()
        },
        0,
    );
    assert_eq!(json(&rig.api(0, "/v1/state?c=f"))["rate"], 2.0);
    assert_eq!(json(&rig.api(0, "/v1/state?c=f&s=8"))["rate"], 4.0);
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::Slowed,
            rate: Some(f64::NAN),
            reverb: None,
            crossfx_available: true,
            ..Snapshot::normal()
        },
        0,
    );
    assert_eq!(json(&rig.api(0, "/v1/state?c=f"))["rate"], 0.85);
    let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
    for strength in [10, 50, 100] {
        let params = ReverbParams::new(strength, &tuning);
        let settings = tuning.settings(strength);
        assert!((params.wet_db - settings.wet_db).abs() < 0.01);
        assert!((params.rt60_s - settings.rt60_s).abs() < 0.01);
    }
}

#[test]
fn a_rate_or_strength_change_bumps_the_version_but_not_mode_since_four_times_a_second() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let (since, start) = (rig.core.mode_since(), rig.core.version());
    assert_eq!(since, start);
    let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
    // A drag: a new strength every 20 ms for 2 s.
    let mut last_strength = 50;
    for step in 0..100_u64 {
        let now = 10 + step * 20;
        last_strength = 10 + u8::try_from(step % 90).unwrap();
        rig.core.publish(
            Snapshot {
                mode: SpeedMode::SlowedReverb,
                rate: Some(0.85),
                reverb: Some(ReverbParams::new(last_strength, &tuning)),
                crossfx_available: true,
                ..Snapshot::normal()
            },
            now,
        );
        if now % 100 == 0 {
            rig.core.housekeep(now);
        }
    }
    let during = rig.core.version() - start;
    assert!((6..=9).contains(&during), "{during} bumps in 2 s");
    assert_eq!(rig.core.mode_since(), since);
    // Released: the last value is served once the 250 ms have passed.
    rig.core.housekeep(2400);
    let body = json(&rig.api(2400, "/v1/state?c=f1&v=0"));
    assert_eq!(body["reverb"]["strength"], last_strength);
    assert_eq!(body["mode_since"], since);
    // A rate change likewise.
    let before = rig.core.version();
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::SlowedReverb,
            rate: Some(0.8),
            reverb: Some(ReverbParams::new(last_strength, &tuning)),
            crossfx_available: true,
            ..Snapshot::normal()
        },
        3000,
    );
    assert_eq!(rig.core.version(), before + 1);
    assert_eq!(rig.core.mode_since(), since);
    // The same snapshot again changes nothing.
    rig.core.publish(rig.core.served().clone(), 4000);
    assert_eq!(rig.core.version(), before + 1);
    // A new mode moves both at once, coalescing or not.
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::Speed,
            rate: Some(1.25),
            reverb: None,
            crossfx_available: true,
            ..Snapshot::normal()
        },
        4001,
    );
    assert_eq!(rig.core.mode_since(), rig.core.version());
    assert_eq!(rig.core.version(), before + 2);
}

#[test]
fn counts_are_clamped_and_versions_are_not() {
    let mut rig = rig();
    rig.api(
        0,
        "/v1/state?c=f1&v=123456789012&m=5000&p=1200&r=0&q=0&x=99999&s=1&h=tampermonkey&k=7",
    );
    let status = rig.core.status(0, DAY);
    assert_eq!(status.playing, 999);
    assert_eq!(status.uncontrolled, 999);
    let client = &rig.core.clients["f1"];
    assert_eq!(client.v, 123_456_789_012);
    assert_eq!(client.k, 7);
    assert_eq!(client.m, 999);
}

// ------------------------------------------------------------------------------- the gate

#[test]
fn the_gate_rises_at_once_and_falls_1_5_s_after_the_last_report_that_needed_it() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let since = rig.core.mode_since();
    let before = rig.core.version();
    // Rising: the very answer says engaged, with a new version but the same mode_since.
    let body = json(&rig.poll(100, "f1", since, 1, 0, 0));
    assert_eq!(body["reverb"]["crossfx_engaged"], true);
    assert_eq!(body["version"], before + 1);
    assert_eq!(body["mode_since"], since);
    assert_eq!(rig.core.take_events(), [BrowserEvent::Engaged(true)]);
    // The frame keeps playing at the new version: 204s, still engaged.
    let version = rig.core.version();
    assert_eq!(rig.poll(600, "f1", version, 1, 0, 0).status, 204);
    // The page takes the reverb over: its reports stop needing CrossFX's. 1.5 s after the last
    // one that did, down.
    rig.poll(1100, "f1", version, 1, 1, 0);
    rig.core.housekeep(1400);
    assert!(rig.core.engaged());
    rig.core.housekeep(2000);
    assert!(rig.core.engaged(), "1.4 s after the last needing report");
    rig.core.housekeep(2100);
    assert!(!rig.core.engaged());
    assert_eq!(rig.core.mode_since(), since);
    assert_eq!(rig.core.version(), version + 1);
    let events = rig.core.take_events();
    assert!(
        events.contains(&BrowserEvent::Engaged(false))
            && !events.contains(&BrowserEvent::Engaged(true))
    );
    // The track plays on, so the Hall's tail rings out under it.
    assert_eq!(tails(&events), []);
    // A frame that stops polling altogether (a closed tab) falls the same way.
    rig.poll(3000, "f2", rig.core.version(), 2, 0, 0);
    assert!(rig.core.engaged());
    rig.core.housekeep(4499);
    assert!(rig.core.engaged());
    rig.core.housekeep(4500);
    assert!(!rig.core.engaged());
    // Nothing plays there any more: its tail goes too.
    assert_eq!(tails(&rig.core.take_events()), [TailEnd::Stopped]);
}

fn tails(events: &[BrowserEvent]) -> Vec<TailEnd> {
    events
        .iter()
        .filter_map(|event| match event {
            BrowserEvent::Tail(end) => Some(*end),
            _ => None,
        })
        .collect()
}

#[test]
fn a_paused_track_gives_the_hall_up_at_once_whatever_the_scripts_revision() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    rig.poll(100, "f1", rig.core.version(), 1, 0, 0);
    let _ = rig.core.take_events();
    // A report of a script before revision 5 (no `z`): nothing plays in the frame.
    rig.poll(600, "f1", rig.core.version(), 0, 0, 0);
    assert!(!rig.core.engaged());
    assert_eq!(
        rig.core.take_events(),
        [
            BrowserEvent::Tail(TailEnd::Stopped),
            BrowserEvent::Engaged(false)
        ]
    );
    // Played on soon after: what is left of the tail goes quickly, whichever edge the app saw.
    rig.poll(900, "f1", rig.core.version(), 1, 0, 0);
    let events = rig.core.take_events();
    assert_eq!(tails(&events), [TailEnd::Moved]);
    assert!(events.contains(&BrowserEvent::Engaged(true)));
    // And later than that the tail is long gone.
    rig.poll(1400, "f1", rig.core.version(), 0, 0, 0);
    let _ = rig.core.take_events();
    rig.poll(3000, "f1", rig.core.version(), 1, 0, 0);
    assert_eq!(tails(&rig.core.take_events()), []);
    // While another frame's track needs the Hall, its room is left alone.
    rig.poll(3100, "f2", rig.core.version(), 1, 0, 0);
    let _ = rig.core.take_events();
    rig.poll(3200, "f1", rig.core.version(), 0, 0, 0);
    assert!(rig.core.engaged());
    assert_eq!(tails(&rig.core.take_events()), []);
    // A frame with a reverb of its own in the page does not keep the Hall's tail.
    rig.poll(3300, "page", rig.core.version(), 1, 1, 0);
    rig.poll(3300, "f2", rig.core.version(), 0, 0, 0);
    assert_eq!(tails(&rig.core.take_events()), [TailEnd::Stopped]);
}

#[test]
fn a_counted_end_empties_the_room_under_a_track_that_plays_on() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let report = |rig: &mut Rig, now: u64, frame: &str, p: u16, x: u16, z: u16| {
        let target = format!(
            "/v1/state?c={frame}&v={v}&i={i}&m=2&p={p}&r=0&q=0&x={x}&s=5&k=1&z={z}",
            v = rig.core.version(),
            i = rig.core.instance()
        );
        rig.api(now, &target);
        tails(&rig.core.take_events())
    };
    assert_eq!(report(&mut rig, 100, "f1", 1, 0, 7), []);
    assert_eq!(report(&mut rig, 600, "f1", 1, 0, 7), [], "playing on");
    // A seek: the same track, another place.
    assert_eq!(report(&mut rig, 700, "f1", 1, 0, 8), [TailEnd::Moved]);
    assert!(rig.core.engaged());
    // The counter comes round.
    assert_eq!(report(&mut rig, 900, "f1", 1, 0, 0), [TailEnd::Moved]);
    // Paused while a live stream the script leaves alone plays in the same frame.
    assert_eq!(report(&mut rig, 1000, "f1", 0, 1, 1), [TailEnd::Stopped]);
    assert!(!rig.core.engaged());
    // Two frames on the one room: neither empties it under the other.
    report(&mut rig, 3000, "f1", 1, 0, 1);
    report(&mut rig, 3100, "f2", 1, 0, 0);
    assert_eq!(report(&mut rig, 3200, "f2", 1, 0, 1), []);
    assert_eq!(report(&mut rig, 3300, "f1", 0, 0, 2), []);
    assert!(rig.core.engaged());
    // The counter alone is no change worth telling the window of.
    let changes = rig.core.counts_dirty;
    rig.core.counts_dirty = false;
    report(&mut rig, 3400, "f2", 1, 0, 2);
    assert!(!rig.core.counts_dirty, "{changes}");
}

#[test]
fn only_audible_undecided_elements_at_the_current_mode_raise_the_gate() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let since = rig.core.mode_since();
    // Below mode_since: the frame still applies the previous mode.
    rig.poll(10, "f1", since - 1, 1, 0, 0);
    // Reverbed in the page, or pending, or both: never.
    rig.poll(10, "f2", since, 2, 2, 0);
    rig.poll(10, "f3", since, 1, 0, 1);
    rig.poll(10, "f4", since, 3, 1, 2);
    rig.poll(10, "f5", since, 0, 0, 0);
    rig.core.housekeep(300);
    assert!(!rig.core.engaged());
    // p > r + q at a version >= mode_since: up.
    rig.poll(400, "f4", since, 3, 1, 1);
    assert!(rig.core.engaged());
}

#[test]
fn a_drag_of_rate_bumps_never_drops_the_gate() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let since = rig.core.mode_since();
    rig.poll(10, "f1", since, 1, 0, 0);
    assert!(rig.core.engaged());
    let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
    let mut applied = rig.core.version();
    for step in 0..40_u64 {
        let now = 20 + step * 100;
        rig.core.publish(
            Snapshot {
                mode: SpeedMode::SlowedReverb,
                rate: Some(0.6 + 0.005 * f64::from(u32::try_from(step).unwrap())),
                reverb: Some(ReverbParams::new(50, &tuning)),
                crossfx_available: true,
                ..Snapshot::normal()
            },
            now,
        );
        rig.core.housekeep(now);
        assert!(rig.core.engaged(), "step {step}");
        // The frame applies each version a poll later, always >= mode_since.
        if step % 5 == 0 {
            let body = rig.poll(now, "f1", applied, 1, 0, 0);
            if body.status == 200 {
                applied = json(&body)["version"].as_u64().unwrap();
            }
        }
    }
    assert_eq!(rig.core.mode_since(), since);
}

#[test]
fn the_gate_needs_slowed_reverb_and_an_available_hall() {
    let mut rig = rig();
    rig.core.publish(
        Snapshot {
            mode: SpeedMode::Slowed,
            rate: Some(0.85),
            reverb: None,
            crossfx_available: true,
            ..Snapshot::normal()
        },
        0,
    );
    rig.poll(10, "f1", rig.core.mode_since(), 1, 0, 0);
    assert!(!rig.core.engaged(), "Slowed has no reverb");
    rig.slowed_reverb(1000, false);
    rig.poll(1010, "f1", rig.core.mode_since(), 1, 0, 0);
    assert!(!rig.core.engaged(), "the original FxSound holds the device");
    let body = json(&rig.poll(1020, "f1", 0, 1, 0, 0));
    assert_eq!(body["reverb"]["crossfx_available"], false);
    assert_eq!(body["reverb"]["crossfx_engaged"], false);
}

#[test]
fn a_change_of_availability_reaches_a_frame_reverbed_in_the_page_at_its_next_poll() {
    // The original FxSound quits while a frame reverbs in the page (V2-4): false -> true bumps
    // the version, so the frame's next poll gets a 200 that says so.
    let mut rig = rig();
    rig.slowed_reverb(0, false);
    let body = json(&rig.poll(10, "f1", 0, 1, 1, 0));
    let version = body["version"].as_u64().unwrap();
    assert_eq!(body["reverb"]["crossfx_available"], false);
    assert_eq!(rig.poll(500, "f1", version, 1, 1, 0).status, 204);
    rig.slowed_reverb(1000, true);
    assert_eq!(rig.core.version(), version + 1);
    let body = json(&rig.poll(1010, "f1", version, 1, 1, 0));
    assert_eq!(body["reverb"]["crossfx_available"], true);
    assert_eq!(body["reverb"]["crossfx_engaged"], false);
    assert_eq!(body["mode_since"], rig.core.mode_since());
    // And back (on Linux: the browser's streams leave the lane, `browser_not_on_lane`).
    let version = rig.core.version();
    rig.slowed_reverb(2000, false);
    assert_eq!(rig.core.version(), version + 1);
}

#[test]
fn engagement_reaches_a_frame_holding_the_previous_version() {
    // Another frame raises the gate (V2-3): the frame reverbing in the page hears of it at its
    // next poll, as a 200.
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let body = json(&rig.poll(10, "page", 0, 1, 1, 0));
    let version = body["version"].as_u64().unwrap();
    assert_eq!(rig.poll(500, "page", version, 1, 1, 0).status, 204);
    rig.poll(600, "spotify", version, 1, 0, 0);
    let body = json(&rig.poll(1000, "page", version, 1, 1, 0));
    assert_eq!(body["reverb"]["crossfx_engaged"], true);
}

#[test]
fn leaving_slowed_reverb_or_the_power_off_disengages_at_once() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    rig.poll(10, "f1", rig.core.mode_since(), 1, 0, 0);
    assert!(rig.core.engaged());
    rig.core.take_events();
    // The app serves Normal with the power off (design §3.2, answer 4).
    rig.core.publish(Snapshot::normal(), 20);
    assert!(!rig.core.engaged());
    assert_eq!(rig.core.take_events(), [BrowserEvent::Engaged(false)]);
    let body = json(&rig.api(30, "/v1/state?c=f1&v=0"));
    assert!(body["rate"].is_null());
}

// ------------------------------------------------------------------------------- nonces

#[test]
fn a_landing_page_lives_ten_minutes_then_says_the_link_expired() {
    let mut rig = rig();
    let url = rig.core.add_nonce(NONCE.to_owned(), NonceKind::Check, 0);
    assert_eq!(url, format!("http://127.0.0.1:{PORT}/install/{NONCE}/"));
    let landing = format!("/install/{NONCE}/");
    let page = rig.get(1000, &landing, &[]);
    assert_eq!(page.status, 200);
    assert_eq!(page.content_type, Some("text/html; charset=utf-8"));
    assert_eq!(
        page.header_value("Content-Security-Policy"),
        Some(LANDING_CSP)
    );
    assert!(proof(&page).is_none());
    let html = String::from_utf8(page.body.clone()).unwrap();
    assert!(html.contains(&format!(
        "http://127.0.0.1:{PORT}/install/{NONCE}/crossfx.user.js"
    )));
    assert!(!html.contains(rig.secrets.key()) && !html.contains(rig.secrets.proof()));
    assert!(!html.contains(rig.secrets.events()));
    let js = rig.get(1000, &format!("/install/{NONCE}/page.js"), &[]);
    assert_eq!(js.content_type, Some("text/javascript; charset=utf-8"));
    assert!(rig.core.has_live_nonce(NONCE_LIFE_MS - 1));
    // Expired: the landing path gets the "Link expired" page, the others an empty 404.
    let expired = rig.get(NONCE_LIFE_MS, &landing, &[]);
    assert_eq!(expired.status, 410);
    assert_eq!(
        expired.header_value("Content-Security-Policy"),
        Some(EXPIRED_CSP)
    );
    assert!(EXPIRED_CSP.contains("script-src 'none'"));
    let text = String::from_utf8(expired.body).unwrap();
    assert!(text.contains("Link expired") && !text.contains("<script"));
    for file in ["page.js", "seen", "crossfx.user.js"] {
        let response = rig.get(NONCE_LIFE_MS, &format!("/install/{NONCE}/{file}"), &[]);
        assert_eq!(response.status, 404, "{file}");
        assert!(response.body.is_empty());
    }
    assert!(!rig.core.has_live_nonce(NONCE_LIFE_MS));
    // A link that never was: the same.
    assert_eq!(
        rig.get(0, &format!("/install/{OTHER_NONCE}/"), &[]).status,
        410
    );
    // Not 32 hex: just a 404.
    assert_eq!(rig.get(0, "/install/0011/", &[]).status, 404);
    assert_eq!(
        rig.get(0, &format!("/install/{}/", NONCE.to_uppercase()), &[])
            .status,
        404
    );
}

#[test]
fn the_expired_page_passes_the_same_checks_as_the_landing_page() {
    let mut rig = rig();
    let landing = format!("/install/{OTHER_NONCE}/");
    assert_eq!(
        rig.get(0, &landing, &[("Sec-Fetch-Site", "cross-site")])
            .status,
        403
    );
    assert_eq!(
        rig.get(0, &landing, &[("Sec-Fetch-Dest", "iframe")]).status,
        403
    );
    assert_eq!(
        rig.get(0, &landing, &[("Host", "localhost:40000")]).status,
        421
    );
}

#[test]
fn seen_reports_the_fetch_and_only_this_links_hello() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    let seen = format!("/install/{NONCE}/seen");
    let body = json(&rig.get(12_000, &seen, &[]));
    assert_eq!(body["fetched"], false);
    assert_eq!(body["seen"], false);
    assert!(body["script"].is_null() && body["handler"].is_null());
    assert_eq!(body["expires_in_s"], 588);
    rig.get(13_000, &format!("/install/{NONCE}/crossfx.user.js"), &[]);
    assert_eq!(json(&rig.get(13_000, &seen, &[]))["fetched"], true);
    // A poll from another browser, a hello without `l`, or with another nonce: still unseen.
    rig.api(
        14_000,
        &format!("/v1/state?c=f1&v=0&s={SCRIPT_REV}&h=violentmonkey"),
    );
    rig.api(
        14_000,
        &format!("/v1/hello?c=a&s={SCRIPT_REV}&h=violentmonkey&n={NONCE}"),
    );
    rig.api(
        14_000,
        &format!("/v1/hello?c=a&s={SCRIPT_REV}&h=violentmonkey&l=1&n={OTHER_NONCE}"),
    );
    rig.api(
        14_000,
        &format!("/v1/hello?c=a&s={SCRIPT_REV}&h=violentmonkey&l=1"),
    );
    assert_eq!(json(&rig.get(14_000, &seen, &[]))["seen"], false);
    rig.api(
        15_000,
        &format!("/v1/hello?c=a&s={SCRIPT_REV}&h=scriptcat&j=1&l=1&n={NONCE}"),
    );
    let body = json(&rig.get(15_000, &seen, &[]));
    assert_eq!(body["seen"], true);
    assert_eq!(body["script"], SCRIPT_REV);
    assert_eq!(body["handler"], "scriptcat");
    assert_eq!(body["expires_in_s"], 585);
}

#[test]
fn only_an_install_link_opens_the_script_tab_once() {
    let mut rig = rig();
    let script_url = format!("http://127.0.0.1:{PORT}/install/{NONCE}/crossfx.user.js");
    // On the first page.js or seen.
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    rig.get(500, &format!("/install/{NONCE}/"), &[]);
    assert!(rig.core.take_events().is_empty(), "not on the page itself");
    rig.get(600, &format!("/install/{NONCE}/page.js"), &[]);
    assert_eq!(
        rig.core.take_events(),
        [BrowserEvent::OpenScript {
            url: script_url.clone()
        }]
    );
    rig.get(700, &format!("/install/{NONCE}/seen"), &[]);
    rig.core.housekeep(20_000);
    assert!(rig.core.take_events().is_empty(), "once");
    // By the 10 s fallback when the page never loads.
    let mut rig = rig_with(ManagerStatus::Unchecked);
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    rig.core.housekeep(9_999);
    assert!(rig.core.take_events().is_empty());
    rig.core.housekeep(10_000);
    assert_eq!(
        rig.core.take_events(),
        [BrowserEvent::OpenScript { url: script_url }]
    );
    rig.get(11_000, &format!("/install/{NONCE}/seen"), &[]);
    rig.core.housekeep(30_000);
    assert!(rig.core.take_events().is_empty());
    // Never for «Проверить», a copied link, --browser-install-url or D-Bus, even after 10 s.
    for kind in [NonceKind::Check, NonceKind::Link] {
        let mut rig = rig_with(ManagerStatus::Unchecked);
        rig.core.add_nonce(NONCE.to_owned(), kind, 0);
        rig.get(500, &format!("/install/{NONCE}/page.js"), &[]);
        rig.get(600, &format!("/install/{NONCE}/seen"), &[]);
        rig.core.housekeep(10_000);
        rig.core.housekeep(60_000);
        assert!(
            !rig.core
                .take_events()
                .iter()
                .any(|event| matches!(event, BrowserEvent::OpenScript { .. })),
            "{kind:?}"
        );
    }
}

#[test]
fn each_kind_of_link_has_its_own_first_line() {
    let mut lines = Vec::new();
    for kind in [NonceKind::Install, NonceKind::Check, NonceKind::Link] {
        let mut rig = rig();
        rig.core.add_nonce(NONCE.to_owned(), kind, 0);
        let html = String::from_utf8(rig.get(0, &format!("/install/{NONCE}/"), &[]).body).unwrap();
        assert!(html.contains(&format!("data-nonce-kind=\"{}\"", kind.key())));
        let lead = html
            .lines()
            .find(|line| line.starts_with("<p id=\"lead\" class=\"lead\">"))
            .unwrap()
            .to_owned();
        lines.push(lead);
    }
    assert!(lines[0].contains("opened the script in the next tab"));
    assert!(lines[1].contains("Checking whether"));
    assert!(lines[2].contains("below"));
}

#[test]
fn the_script_is_served_as_text_under_a_live_link_and_counted_under_a_dead_one() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Link, 0);
    let response = rig.get(0, &format!("/install/{NONCE}/crossfx.user.js"), &[]);
    assert_eq!(response.status, 200);
    assert_eq!(response.content_type, Some("text/plain; charset=utf-8"));
    assert!(proof(&response).is_none());
    let text = String::from_utf8(response.body).unwrap();
    assert!(text.starts_with("// ==UserScript=="));
    assert!(text.contains(rig.secrets.key()));
    assert!(text.contains(rig.secrets.events()));
    assert_eq!(rig.core.status(0, DAY).stale_install_fetches, 0);
    for now in [NONCE_LIFE_MS, NONCE_LIFE_MS + 10_000] {
        let response = rig.get(now, &format!("/install/{NONCE}/crossfx.user.js"), &[]);
        assert_eq!(response.status, 404);
    }
    rig.get(0, &format!("/install/{OTHER_NONCE}/crossfx.user.js"), &[]);
    assert_eq!(rig.core.status(0, DAY).stale_install_fetches, 3);
}

// ------------------------------------------------------------------------------- clients

/// `f` (1.3.0): the speeds that were not heard. Absent from an older script and from every frame
/// that never met one; whatever a page may put there is a number or nothing.
#[test]
fn the_status_adds_up_the_speeds_written_again() {
    let mut rig = rig();
    let said = |rig: &Rig, now: u64| {
        let status = rig.core.status(now, DAY);
        (status.rate_retries, status.rate_cured, status.rate_failed)
    };
    rig.api(0, "/v1/state?c=old&v=0&m=1&p=1");
    assert_eq!(said(&rig, 0), (0, 0, 0));
    rig.api(0, "/v1/state?c=f1&v=0&m=1&p=1&f=2.1.0");
    rig.api(0, "/v1/state?c=f2&v=0&m=1&p=0&x=1&f=3.0.1");
    assert_eq!(said(&rig, 0), (5, 1, 1));
    // The frame's own counters: the last report has them, not their sum.
    rig.api(500, "/v1/state?c=f1&v=0&m=1&p=1&f=3.2.0");
    assert_eq!(said(&rig, 500), (6, 2, 1));
    // They count after a pause too, for as long as the frame is there.
    assert_eq!(said(&rig, 60_000), (6, 2, 1));
    assert_eq!(said(&rig, 100_000), (0, 0, 0));
    for (value, counts) in [
        ("", (0, 0, 0)),
        ("7", (7, 0, 0)),
        ("1.2.3.4", (1, 2, 3)),
        ("99999999999.5000.x", (0, 999, 0)),
        ("-1..2", (0, 0, 2)),
    ] {
        rig.api(200_000, &format!("/v1/state?c=f3&v=0&f={value}"));
        assert_eq!(said(&rig, 200_000), counts, "{value:?}");
    }
}

#[test]
fn the_status_counts_frames_managers_engines_worlds_and_warnings() {
    let mut rig = rig_with(ManagerStatus::Unchecked);
    for (frame, h, e, w, extra) in [
        ("f1", "tampermonkey", "chromium", "page", "&d=1"),
        ("f2", "violentmonkey", "gecko", "gecko", "&o=1&j=1"),
        ("f3", "scriptcat", "chromium", "isolated", ""),
        ("f4", "other", "other", "page", ""),
        ("f5", "adguard", "chromium", "page", ""),
    ] {
        rig.api(
            0,
            &format!("/v1/state?c={frame}&v=0&p=1&r=1&q=0&x=2&s=1&h={h}&e={e}&w={w}{extra}"),
        );
    }
    let status = rig.core.status(0, DAY);
    assert_eq!(status.frames, 5);
    assert_eq!(status.playing, 5);
    assert_eq!(status.reverb_in_page, 5);
    assert_eq!(status.uncontrolled, 10);
    assert_eq!(status.duplicates, 1);
    assert_eq!(status.late, 1);
    assert_eq!(status.hook_misses, 1);
    assert_eq!(status.unsupported_handlers, 2, "other and an unknown name");
    assert_eq!(status.handlers["tampermonkey"], 1);
    assert_eq!(status.handlers["adguard"], 1);
    assert_eq!(status.engines["chromium"], 3);
    assert_eq!(
        status.worlds,
        Worlds {
            page: 3,
            gecko: 1,
            isolated: 1
        }
    );
    assert_eq!(status.oldest_script, Some(1));
    assert_eq!(status.script_seen, 1);
    assert_eq!(status.last_seen_days, Some(0));
    assert_eq!(rig.core.status(0, DAY + 3).last_seen_days, Some(3));
    // ScriptCat counts as unsupported only while its status says so.
    let mut strict = rig_with(ManagerStatus::Unsupported);
    strict.api(0, "/v1/state?c=f3&v=0&h=scriptcat");
    assert_eq!(strict.core.status(0, DAY).unsupported_handlers, 1);
    let mut official = rig_with(ManagerStatus::Official);
    official.api(0, "/v1/state?c=f3&v=0&h=scriptcat");
    assert_eq!(official.core.status(0, DAY).unsupported_handlers, 0);
}

#[test]
fn clients_expire_after_90_s_and_the_oldest_goes_when_full() {
    let mut rig = rig();
    rig.api(0, "/v1/state?c=old&v=0");
    rig.api(50_000, "/v1/state?c=new&v=0");
    rig.core.housekeep(89_999);
    assert_eq!(rig.core.status(89_999, DAY).frames, 2);
    rig.core.housekeep(90_000);
    assert_eq!(rig.core.status(90_000, DAY).frames, 1);
    assert!(rig.core.clients.contains_key("new"));
    for i in 0..MAX_CLIENTS + 10 {
        rig.api(100_000 + i as u64, &format!("/v1/state?c=f{i}&v=0"));
    }
    assert_eq!(rig.core.clients.len(), MAX_CLIENTS);
    assert!(!rig.core.clients.contains_key("f0"));
    assert!(
        rig.core
            .clients
            .contains_key(&format!("f{}", MAX_CLIENTS + 9))
    );
}

#[test]
fn a_silent_frames_players_leave_the_counts_after_5_s_and_the_frame_after_90() {
    // Live check, b5: a closed or reloaded page's players were counted for up to 90 s more.
    let mut rig = rig();
    let clients = |rig: &mut Rig, now: u64| {
        rig.core.housekeep(now);
        rig.core.take_events().contains(&BrowserEvent::Clients)
    };
    rig.api(
        0,
        "/v1/state?c=closed&v=0&p=3&r=1&q=1&x=2&j=1&d=1&o=1&h=tampermonkey&e=chromium&w=page&s=1",
    );
    rig.api(0, "/v1/state?c=paused&v=0&m=1");
    assert!(clients(&mut rig, 0));
    let players = |rig: &Rig, now| {
        let status = rig.core.status(now, DAY);
        (
            status.playing,
            status.reverb_in_page,
            status.pending_in_page,
            status.uncontrolled,
        )
    };
    assert_eq!(players(&rig, PLAYERS_LIFE_MS - 1), (3, 1, 1, 2));
    assert!(!clients(&mut rig, PLAYERS_LIFE_MS - 1));
    assert_eq!(players(&rig, PLAYERS_LIFE_MS), (0, 0, 0, 0));
    assert!(clients(&mut rig, PLAYERS_LIFE_MS), "the window is told");
    assert!(!clients(&mut rig, PLAYERS_LIFE_MS + 2000), "once");
    // Everything else about the frame stays for its 90 s.
    let status = rig.core.status(CLIENT_LIFE_MS - 1, DAY);
    assert_eq!(status.frames, 2);
    assert_eq!(
        (status.late, status.duplicates, status.hook_misses),
        (1, 1, 1)
    );
    assert_eq!(status.handlers["tampermonkey"], 1);
    assert_eq!(status.engines["chromium"], 1);
    assert_eq!(status.worlds.page, 1);
    // A frame with nothing playing, polling every 5 s or more: no event at each of its polls.
    rig.api(8000, "/v1/state?c=paused&v=0&m=1");
    assert!(!clients(&mut rig, 10_000));
    // The silent frame comes back with the same report: counted, and the window told.
    rig.api(
        12_000,
        "/v1/state?c=closed&v=0&p=3&r=1&q=1&x=2&j=1&d=1&o=1&h=tampermonkey&e=chromium&w=page&s=1",
    );
    assert_eq!(players(&rig, 12_000), (3, 1, 1, 2));
    assert!(clients(&mut rig, 12_000));
}

#[test]
fn the_counts_event_comes_at_most_once_a_second() {
    let mut rig = rig();
    let mut events = 0;
    for step in 0..40_u64 {
        let now = step * 100;
        rig.api(now, &format!("/v1/state?c=f{step}&v=0&p=1"));
        rig.core.housekeep(now);
        events += rig
            .core
            .take_events()
            .iter()
            .filter(|event| **event == BrowserEvent::Clients)
            .count();
    }
    assert!((3..=5).contains(&events), "{events} in 4 s");
}

#[test]
fn nothing_secret_is_in_the_debug_output() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    let debug = format!("{:?}", rig.core);
    for secret in [
        rig.secrets.key(),
        rig.secrets.proof(),
        rig.secrets.events(),
        NONCE,
    ] {
        assert!(!debug.contains(secret), "{debug}");
    }
    let status = serde_json::to_string(&rig.core.status(0, DAY)).unwrap();
    for secret in [
        rig.secrets.key(),
        rig.secrets.proof(),
        rig.secrets.events(),
        NONCE,
    ] {
        assert!(!status.contains(secret));
    }
}

// ------------------------------------------------------------------------- review round 1

/// A frame still holding the last instance's answer reports that instance's `i` and version: the
/// gate takes nothing from it until it reports this instance's (review finding pa6).
#[test]
fn a_report_from_another_instance_never_raises_the_gate() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let since = rig.core.mode_since();
    // The old instance's version is far above this one's mode_since.
    let foreign = "/v1/state?c=f1&v=40&i=fedcba9876543210&m=1&p=1&r=0&q=0&x=0&s=1&k=1";
    let body = json(&rig.api(100, foreign));
    assert_eq!(body["reverb"]["crossfx_engaged"], false);
    assert!(!rig.core.engaged());
    rig.core.housekeep(300);
    assert!(!rig.core.engaged());
    // No `i` at all (a frame that applied nothing yet) is no better.
    rig.api(400, "/v1/state?c=f2&v=40&m=1&p=1&r=0&q=0&x=0&s=1&k=1");
    assert!(!rig.core.engaged());
    assert!(
        !rig.core
            .take_events()
            .contains(&BrowserEvent::Engaged(true))
    );
    // The same frame on this instance's answer does.
    let body = json(&rig.poll(600, "f1", since, 1, 0, 0));
    assert_eq!(body["reverb"]["crossfx_engaged"], true);
}

/// A script seen for the first time is news for the app even when no frame's counts change: the
/// server keeps listening for it (review finding pa7).
#[test]
fn a_newly_seen_script_raises_the_counts_event() {
    let mut rig = rig();
    rig.core.housekeep(0);
    let _ = rig.core.take_events();
    // A landing page's hello: no frame entry, no counts.
    rig.api(
        100,
        &format!("/v1/hello?c=a&s=1&h=tampermonkey&l=1&n={NONCE}"),
    );
    rig.core.housekeep(2000);
    assert!(
        rig.core.take_events().contains(&BrowserEvent::Clients),
        "script_seen 0 -> 1 is said"
    );
    assert_eq!(rig.core.status(2000, DAY).script_seen, 1);
    // The same revision again is not.
    rig.api(2100, "/v1/hello?c=b&s=1&h=tampermonkey");
    rig.core.housekeep(4000);
    assert!(!rig.core.take_events().contains(&BrowserEvent::Clients));
}

/// `crossfx_available` is no slider: its change is served at once even right after a strength
/// bump, which the coalescing would otherwise hold for up to half a second (review finding pb4).
#[test]
fn a_change_of_availability_is_never_held_by_the_coalescing() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
    let at = |strength: u8, available: bool| Snapshot {
        mode: SpeedMode::SlowedReverb,
        rate: Some(0.85),
        reverb: Some(ReverbParams::new(strength, &tuning)),
        crossfx_available: available,
        ..Snapshot::normal()
    };
    rig.core.publish(at(60, true), 300);
    let version = rig.core.version();
    // 50 ms later the lane is lost: served now, with the strength it carries.
    rig.core.publish(at(70, false), 350);
    assert_eq!(rig.core.version(), version + 1);
    assert!(!rig.core.served().crossfx_available);
    assert_eq!(
        rig.core.served().reverb.map(|reverb| reverb.strength),
        Some(70)
    );
    // A strength change right after it still waits its turn.
    rig.core.publish(at(80, false), 400);
    assert_eq!(rig.core.version(), version + 1);
    rig.core.housekeep(600);
    assert_eq!(rig.core.version(), version + 2);
}

/// An update's landing page is `seen` only by the revision CrossFX serves: the older script
/// already installed answers there first, and must not make the page say "Installed" (review
/// finding pc3).
#[test]
fn only_the_served_revision_makes_a_landing_page_seen() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    let seen = format!("/install/{NONCE}/seen");
    let older = SCRIPT_REV - 1;
    rig.api(
        1000,
        &format!("/v1/hello?c=a&s={older}&h=tampermonkey&l=1&n={NONCE}"),
    );
    assert_eq!(json(&rig.get(1000, &seen, &[]))["seen"], false);
    rig.api(
        2000,
        &format!("/v1/hello?c=a&s={SCRIPT_REV}&h=tampermonkey&l=1&n={NONCE}"),
    );
    let body = json(&rig.get(2000, &seen, &[]));
    assert_eq!(body["seen"], true);
    assert_eq!(body["script"], SCRIPT_REV);
    // A newer one (a CrossFX downgraded under it) answers too.
    rig.core
        .add_nonce(OTHER_NONCE.to_owned(), NonceKind::Check, 3000);
    rig.api(
        3000,
        &format!(
            "/v1/hello?c=a&s={}&h=tampermonkey&l=1&n={OTHER_NONCE}",
            SCRIPT_REV + 1
        ),
    );
    let body = json(&rig.get(3000, &format!("/install/{OTHER_NONCE}/seen"), &[]));
    assert_eq!(body["seen"], true);
}

/// A nonce that differs from a live one anywhere, the last digit included, opens nothing
/// (the comparison is constant-time, review finding pa11).
#[test]
fn a_nonce_one_digit_off_is_dead() {
    let mut rig = rig();
    rig.core.add_nonce(NONCE.to_owned(), NonceKind::Install, 0);
    let near = format!("{}e", &NONCE[..31]);
    assert_eq!(
        rig.get(1000, &format!("/install/{near}/seen"), &[]).status,
        404
    );
    assert_eq!(
        rig.get(1000, &format!("/install/{NONCE}/seen"), &[]).status,
        200
    );
}

/// A script whose manager handed it a `204` without its headers asks again without `i` (live
/// check, b11): the whole state, with the gate, the version and the counts as they were. A
/// version of 0 beside `i` would end the gate's hold, which is why the script does not send one.
#[test]
fn asking_for_the_whole_state_again_leaves_the_gate_alone() {
    let mut rig = rig();
    rig.slowed_reverb(0, true);
    let since = rig.core.mode_since();
    rig.poll(100, "f1", since, 1, 0, 0);
    let version = rig.core.version();
    assert_eq!(rig.poll(600, "f1", version, 1, 0, 0).status, 204);
    rig.core.housekeep(2000);
    assert!(rig.core.engaged());
    assert_eq!(rig.poll(2050, "f1", version, 1, 0, 0).status, 204);
    let _ = rig.core.take_events();
    let again = format!(
        "/v1/state?c=f1&v={version}&m=1&p=1&r=0&q=0&x=0&t=1&h=tampermonkey&e=chromium&j=0&w=page\
         &o=0&s=1&d=0&k=1"
    );
    let body = json(&rig.api(2060, &again));
    assert_eq!(body["version"], version);
    assert_eq!(body["reverb"]["crossfx_engaged"], true);
    // The hold runs from the poll before it, and nothing changed for the app.
    rig.core.housekeep(3549);
    assert!(rig.core.engaged());
    assert_eq!(rig.core.take_events(), []);
    rig.core.housekeep(3550);
    assert!(!rig.core.engaged());
    // With a version of 0 beside `i` instead, the gate falls at once.
    rig.poll(4000, "f1", rig.core.version(), 1, 0, 0);
    assert!(rig.core.engaged());
    rig.poll(4010, "f1", 0, 1, 0, 0);
    assert!(!rig.core.engaged());
}

// ------------------------------------------------------------------- the additions of 1.3.0

fn hall_params() -> ReverbParams {
    ReverbParams::new(50, &crossfx_core::reverb::HallTuning::DEFAULT)
}

/// `mode` at its default speed, as the app publishes it with nothing of 1.3.0 set.
fn plain(mode: SpeedMode) -> Snapshot {
    Snapshot {
        mode,
        rate: mode.default_rate(),
        reverb: Some(hall_params()),
        reverb_on: mode.has_reverb(),
        ..Snapshot::normal()
    }
}

fn a_rule(host: &str, mode: SpeedMode, rate: Option<f64>, reverb_on: bool) -> ResolvedRule {
    ResolvedRule {
        host: host.to_owned(),
        mode,
        rate,
        reverb_on,
    }
}

fn keys_of(body: &serde_json::Value) -> Vec<&str> {
    let mut keys: Vec<_> = body
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn with_nothing_set_the_answer_is_the_one_1_2_gave_to_every_script() {
    for mode in SpeedMode::ALL {
        for revision in [0, 7, 8] {
            let mut rig = rig();
            rig.core.publish(plain(mode), 0);
            let body = json(&rig.api(0, &format!("/v1/state?c=f&k=1&s={revision}")));
            let mut keys = vec![
                "api",
                "app",
                "instance",
                "mode",
                "mode_since",
                "poll_ms",
                "preserves_pitch",
                "rate",
                "version",
            ];
            if mode == SpeedMode::SlowedReverb {
                keys.push("reverb");
                keys.sort_unstable();
            }
            assert_eq!(keys_of(&body), keys, "{mode:?} to revision {revision}");
            assert_eq!(body["preserves_pitch"], mode == SpeedMode::Original);
            assert_eq!(body["rate"].as_f64(), mode.default_rate());
        }
    }
}

#[test]
fn the_pitch_is_kept_in_every_mode_when_asked_and_is_no_new_mode() {
    let mut rig = rig();
    let mut now = 0;
    for mode in SpeedMode::ALL {
        for keep_pitch in [false, true] {
            now += 1000;
            rig.core.publish(plain(mode), now);
            let (version, since) = (rig.core.version(), rig.core.mode_since());
            now += 1000;
            rig.core.publish(
                Snapshot {
                    keep_pitch,
                    ..plain(mode)
                },
                now,
            );
            assert_eq!(rig.core.version(), version + u64::from(keep_pitch));
            assert_eq!(rig.core.mode_since(), since);
            // The seventh revision reads the field as well.
            for revision in [7, 8] {
                let body = json(&rig.api(now, &format!("/v1/state?c=f&s={revision}")));
                assert_eq!(
                    body["preserves_pitch"],
                    keep_pitch || mode == SpeedMode::Original,
                    "{mode:?}, {keep_pitch}"
                );
            }
        }
    }
}

#[test]
fn a_script_before_the_eighth_revision_gets_the_nearest_speed_it_takes() {
    // The window asks for an update by the same number.
    let window = crossfx_ui::state::ADDITIONS_SCRIPT_REV;
    assert_eq!(u32::from(FIRST_WIDE_REV), window);
    let summary = |oldest_script| crossfx_ui::state::BrowserSummary {
        oldest_script,
        ..Default::default()
    };
    assert!(summary(Some(window - 1)).script_lacks_additions());
    assert!(!summary(Some(window)).script_lacks_additions());
    assert!(!summary(None).script_lacks_additions());
    let mut rig = rig();
    for (mode, rate, old) in [
        (SpeedMode::Speed, 3.0, 2.0),
        (SpeedMode::Slowed, 0.25, 0.5),
        (SpeedMode::Speed, 1.5, 1.5),
    ] {
        rig.core.publish(
            Snapshot {
                rate: Some(rate),
                ..plain(mode)
            },
            0,
        );
        for (revision, wanted) in [("", old), ("&s=7", old), ("&s=8", rate), ("&s=9", rate)] {
            let body = json(&rig.api(0, &format!("/v1/state?c=f{revision}")));
            assert_eq!(body["rate"], wanted, "{rate} to {revision:?}");
        }
    }
}

#[test]
fn the_reverb_joins_a_mode_with_a_new_mode_since_and_an_old_report_never_raises_the_gate() {
    let mut rig = rig();
    rig.core.publish(plain(SpeedMode::Speed), 0);
    let version = rig.core.version();
    // Plays in Speed, no reverb wanted: nothing is asked for.
    rig.poll(10, "f1", version, 1, 0, 0);
    let with = Snapshot {
        reverb_on: true,
        ..plain(SpeedMode::Speed)
    };
    rig.core.publish(with.clone(), 20);
    assert_eq!(rig.core.version(), version + 1, "at once");
    assert_eq!(rig.core.mode_since(), version + 1);
    assert!(!rig.core.engaged());
    // Its next report still speaks of the version before.
    let body = json(&rig.poll(30, "f1", version, 1, 0, 0));
    assert!(!rig.core.engaged());
    assert_eq!(body["mode"], "speed");
    assert_eq!(body["reverb_on"], true);
    assert_eq!(body["reverb"]["algorithm"], "hall");
    // Then the page decides, or a script that cannot (the seventh revision) leaves it to CrossFX.
    let version = rig.core.version();
    rig.poll(40, "f1", version, 1, 0, 1);
    assert!(!rig.core.engaged());
    rig.poll(50, "f1", version, 1, 0, 0);
    assert!(rig.core.engaged());
    // Off again: at once.
    rig.core.publish(plain(SpeedMode::Speed), 60);
    assert!(!rig.core.engaged());
    let body = json(&rig.api(60, "/v1/state?c=f2"));
    assert!(body.get("reverb").is_none() && body.get("reverb_on").is_none());
    // In Normal as well.
    rig.core.publish(
        Snapshot {
            reverb_on: true,
            ..plain(SpeedMode::Original)
        },
        70,
    );
    let body = json(&rig.api(70, "/v1/state?c=f2"));
    assert!(body["rate"].is_null());
    assert_eq!(body["preserves_pitch"], true);
    assert_eq!(body["reverb_on"], true);
    assert!(body["reverb"].is_object());
}

#[test]
fn the_rules_are_told_of_and_never_told() {
    let mut rig = rig();
    let with = |rules: Vec<ResolvedRule>| Snapshot {
        rules: rules.into(),
        ..plain(SpeedMode::Slowed)
    };
    rig.core.publish(plain(SpeedMode::Slowed), 0);
    let start = rig.core.version();
    let normal = a_rule("secret-site.example", SpeedMode::Original, None, false);
    rig.core.publish(with(vec![normal.clone()]), 10);
    assert_eq!(rig.core.mode_since(), start + 1, "a new list begins anew");
    let response = rig.api(10, "/v1/state?c=f&s=8");
    let body = json(&response);
    assert_eq!(body["rules"], true);
    assert!(body.get("rule").is_none());
    assert_eq!(body["mode"], "slowed");
    assert!(!String::from_utf8_lossy(&response.body).contains("secret-site"));
    // A rule's speed is a slider like the mode's: a new version, coalesced, the same beginning.
    let fast = a_rule("b.example", SpeedMode::Speed, Some(1.5), false);
    rig.core
        .publish(with(vec![normal.clone(), fast.clone()]), 2000);
    let since = rig.core.mode_since();
    let faster = ResolvedRule {
        rate: Some(9.0),
        ..fast
    };
    rig.core.publish(with(vec![normal, faster]), 3000);
    assert_eq!(rig.core.mode_since(), since);
    assert_eq!(rig.core.version(), since + 1);
    assert_eq!(rig.core.served().rules[1].rate, Some(4.0));
    rig.core.publish(with(Vec::new()), 4000);
    assert_eq!(rig.core.mode_since(), rig.core.version());
    assert!(
        json(&rig.api(4000, "/v1/state?c=f&s=8"))
            .get("rules")
            .is_none()
    );
}

#[test]
fn a_frame_with_a_rule_has_the_rules_state_and_the_others_the_common_one() {
    let snapshot = Snapshot {
        rules: vec![
            a_rule("a.example", SpeedMode::Original, Some(1.5), false),
            a_rule("b.example", SpeedMode::Speed, None, true),
        ]
        .into(),
        ..plain(SpeedMode::Slowed)
    }
    .normalised();
    assert!(!snapshot.reverb_on);
    assert!(snapshot.reverb.is_some(), "a rule needs it");
    let common = snapshot.frame(None);
    assert_eq!((common.mode, common.rule), (SpeedMode::Slowed, false));
    let a = snapshot.frame(Some(&snapshot.rules[0]));
    assert_eq!((a.mode, a.rate, a.rule), (SpeedMode::Original, None, true));
    let b = snapshot.frame(Some(&snapshot.rules[1]));
    assert_eq!((b.rate, b.reverb_on), (Some(1.25), true));
    // No parameters, no reverb anywhere.
    let none = Snapshot {
        reverb: None,
        ..snapshot
    }
    .normalised();
    assert!(!none.rules[1].reverb_on);
    // And without a rule or a mode that has it, no parameters are kept.
    assert_eq!(plain(SpeedMode::Slowed).normalised().reverb, None);
}

impl Rig {
    /// The answer to a frame of `host` whose script is of the eighth revision: `query` besides the
    /// fingerprints of its site.
    fn site_poll(&mut self, now: u64, frame: &str, host: &str, query: &str) -> Response {
        let prints = site_print::query(self.secrets.proof(), host);
        self.api(now, &format!("/v1/state?c={frame}&s=8{prints}{query}"))
    }

    /// One frame's poll at version `v`, with the reverb left to CrossFX by one player.
    fn reverb_poll(&mut self, now: u64, frame: &str, host: &str, v: u64) -> Response {
        let instance = self.core.instance().to_owned();
        self.site_poll(
            now,
            frame,
            host,
            &format!("&i={instance}&v={v}&k=1&m=1&p=1&r=0&q=0&x=0"),
        )
    }
}

#[test]
fn two_frames_with_rules_of_their_own_are_told_different_things_at_one_version() {
    let mut rig = rig();
    rig.core.publish(
        Snapshot {
            rules: vec![
                a_rule("youtube.com", SpeedMode::Original, None, false),
                a_rule(
                    "music.youtube.com",
                    SpeedMode::SlowedReverb,
                    Some(0.7),
                    true,
                ),
                a_rule("coursera.org", SpeedMode::Speed, Some(3.0), false),
            ]
            .into(),
            ..plain(SpeedMode::Slowed)
        },
        0,
    );
    let mut told = |host: &str| {
        let body = json(&rig.site_poll(10, "f", host, ""));
        assert_eq!(body["version"], 2, "{host}");
        assert_eq!(body["rules"], true, "{host}");
        (
            body["mode"].as_str().expect("a mode").to_owned(),
            body["rate"].as_f64(),
            body.get("rule").is_some(),
            body["reverb"].is_object(),
        )
    };
    let normal = || ("original".to_owned(), None, true, false);
    let common = || ("slowed".to_owned(), Some(0.85), false, false);
    assert_eq!(told("youtube.com"), normal());
    assert_eq!(told("www.youtube.com"), normal());
    assert_eq!(told("a.b.c.d.youtube.com"), normal());
    let music = ("slowed_reverb".to_owned(), Some(0.7), true, true);
    assert_eq!(told("music.youtube.com"), music, "the more exact one");
    assert_eq!(told("x.music.youtube.com"), music);
    let speed = ("speed".to_owned(), Some(3.0), true, false);
    assert_eq!(told("coursera.org"), speed);
    assert_eq!(told("notyoutube.com"), common());
    assert_eq!(told("youtube.com.example"), common());
    // Nothing changed: 204, and with a rule as without one.
    let instance = rig.core.instance().to_owned();
    let same = format!("&i={instance}&v=2&k=1");
    for host in ["youtube.com", "a.example"] {
        assert_eq!(rig.site_poll(20, "f", host, &same).status, 204);
    }
}

#[test]
fn fingerprints_that_are_none_get_the_common_state_and_no_error() {
    let mut rig = rig();
    let rules = |rules: Vec<ResolvedRule>| Snapshot {
        rules: rules.into(),
        ..plain(SpeedMode::Slowed)
    };
    let rule = a_rule("a.example", SpeedMode::Original, None, false);
    rig.core.publish(rules(vec![rule]), 0);
    let good = site_print::query(rig.secrets.proof(), "a.example");
    assert_eq!(good.len(), "&u=".len() + 16);
    for bad in [
        String::new(),
        "&u=".to_owned(),
        good[..good.len() - 1].to_owned(),
        good.to_uppercase().replace("&U", "&u"),
        format!("{good}0"),
        format!("{good}&y=z"),
        good.replace("&u", "&y"),
    ] {
        // Upper-case digits are refused only where there is a letter among them.
        if bad == good {
            continue;
        }
        let body = json(&rig.api(0, &format!("/v1/state?c=f&s=8{bad}")));
        assert_eq!(body["mode"], "slowed", "{bad}");
        assert!(body.get("rule").is_none(), "{bad}");
    }
    // Another CrossFX's fingerprint, made with another proof, is nobody's here.
    let other = site_print::query(Secrets::generate().unwrap().proof(), "a.example");
    let body = json(&rig.api(0, &format!("/v1/state?c=f&s=8{other}")));
    assert_eq!(body["mode"], "slowed");
    // The rules gone (the power off, among others): a fingerprint still sent changes nothing.
    rig.core.publish(Snapshot::normal(), 10);
    let with = json(&rig.api(10, &format!("/v1/state?c=f&s=8{good}")));
    assert_eq!(with, json(&rig.api(10, "/v1/state?c=f&s=8")));
    assert!(with.get("rules").is_none() && with.get("rule").is_none());
}

#[test]
fn neither_a_rules_site_nor_a_frames_fingerprint_is_kept_or_told() {
    let mut rig = rig();
    let rule = a_rule("secret-site.example", SpeedMode::SlowedReverb, None, true);
    let snapshot = Snapshot {
        rules: vec![rule].into(),
        ..plain(SpeedMode::Slowed)
    };
    assert!(!format!("{snapshot:?}").contains("secret-site"));
    rig.core.publish(snapshot, 0);
    let mut said = Vec::new();
    for host in ["secret-site.example", "a.b.other.example"] {
        let response = rig.reverb_poll(10, host.split('.').next().unwrap(), host, 2);
        said.push(String::from_utf8_lossy(&response.body).into_owned());
    }
    said.push(format!("{:?}", rig.core));
    said.push(format!("{:?}", rig.core.clients));
    said.push(format!("{:?}", rig.core.take_events()));
    let status = rig.core.status(20, DAY);
    assert_eq!(status.frames, 2);
    said.push(format!("{status:?}"));
    said.push(serde_json::to_string(&status).unwrap());
    let key = PrintKey::new(rig.secrets.proof()).unwrap();
    for name in ["secret-site.example", "a.b.other.example", "other.example"] {
        let print = key.print(name);
        for text in &said {
            // The client table's keys are the frames' own ids, not sites.
            assert!(!text.contains(name), "{name} in {text}");
            assert!(!text.contains(&format!("{print:016x}")), "{text}");
            assert!(!text.contains(&print.to_string()), "{text}");
        }
    }
}

#[test]
fn a_page_orders_nothing() {
    let mut rig = rig();
    rig.core.publish(plain(SpeedMode::Slowed), 0);
    let before = rig.core.served().clone();
    let version = rig.core.version();
    let instance = rig.core.instance().to_owned();
    let polled = rig.api(
        10,
        &format!(
            "/v1/state?c=f&s=8&i={instance}&v={version}&k=1&mode=speed&rate=4&rule=1&reverb_on=1\
             &hold=1&loop=1&page=1&keep_pitch=1"
        ),
    );
    assert_eq!(polled.status, 204);
    for path in [
        "/v1/mode",
        "/v1/rate",
        "/v1/rules",
        "/v1/page",
        "/v1/state/set",
    ] {
        assert_eq!(rig.api(10, path).status, 404, "{path}");
    }
    assert_eq!(*rig.core.served(), before);
    assert_eq!(rig.core.version(), version);
}

#[test]
fn a_frame_that_is_to_have_no_reverb_never_raises_the_gate() {
    let mut rig = rig();
    // Some other site's rule has the reverb; this frame has the common state, which has none.
    rig.core.publish(
        Snapshot {
            rules: vec![a_rule("a.example", SpeedMode::SlowedReverb, None, true)].into(),
            ..plain(SpeedMode::Slowed)
        },
        0,
    );
    let version = rig.core.version();
    let body = json(&rig.poll(10, "f1", version - 1, 1, 0, 0));
    assert!(body.get("reverb").is_none() && body.get("reverb_on").is_none());
    rig.poll(20, "f1", version, 1, 0, 0);
    assert!(!rig.core.wants_reverb(20));
    assert!(!rig.core.engaged());
}

#[test]
fn the_page_tools_are_served_in_the_interface_language_to_a_script_that_has_them() {
    let mut tools = PageTools::default();
    assert_eq!(ServedPage::new(&tools, true, &english), None);
    tools.set_key(
        crossfx_core::PageAction::Slower,
        crossfx_core::PageKey::parse("Shift+KeyZ"),
    );
    let page = |tools: &PageTools, tr: &dyn Fn(&str) -> String| Snapshot {
        page: ServedPage::new(tools, false, tr).map(Arc::new),
        ..plain(SpeedMode::Original)
    };
    let mut rig = rig();
    rig.core.publish(page(&tools, &english), 0);
    let since = rig.core.mode_since();
    let body = json(&rig.api(0, "/v1/state?c=f&s=8"));
    assert_eq!(
        body["page"],
        serde_json::json!({
            "badge": false,
            "hold_rate": 2.0,
            "keep_pitch": false,
            "keys": [{ "a": "slower", "c": "KeyZ", "s": true }],
            "text": {},
        })
    );
    assert!(json(&rig.api(0, "/v1/state?c=f&s=7")).get("page").is_none());

    // The badge brings the words; another language is another version, and no new mode.
    tools.set_badge(true);
    rig.core.publish(page(&tools, &english), 1000);
    let version = rig.core.version();
    let body = json(&rig.api(1000, "/v1/state?c=f&s=8"));
    assert_eq!(body["page"]["text"]["mode"], "Speed mode of CrossFX");
    assert_eq!(
        body["page"]["text"].as_object().map(serde_json::Map::len),
        Some(PAGE_TEXT.len())
    );
    let long = |_: &str| "\u{44f}".repeat(100);
    rig.core.publish(page(&tools, &long), 2000);
    assert_eq!(rig.core.version(), version + 1);
    assert_eq!(rig.core.mode_since(), since);
    let body = json(&rig.api(2000, "/v1/state?c=f&s=8"));
    let word = body["page"]["text"]["live"].as_str().expect("a word");
    assert_eq!(word.chars().count(), PAGE_TEXT_MAX);
}

// ------------------------------------------------------- the rules and the reverb gate (N9-3)

/// Slowed + Reverb as every frame's mode, with these rules.
fn reverb_with(rules: Vec<ResolvedRule>) -> Snapshot {
    Snapshot {
        rules: rules.into(),
        ..plain(SpeedMode::SlowedReverb)
    }
}

fn engagements(rig: &mut Rig) -> Vec<bool> {
    let events = rig.core.take_events().into_iter();
    events
        .filter_map(|event| match event {
            BrowserEvent::Engaged(engaged) => Some(engaged),
            _ => None,
        })
        .collect()
}

#[test]
fn a_rule_for_another_site_leaves_the_reverb_of_a_frame_alone() {
    let mut rig = rig();
    rig.core.publish(reverb_with(Vec::new()), 0);
    let version = rig.core.version();
    rig.reverb_poll(10, "f1", "a.example", version);
    assert!(rig.core.engaged());
    assert_eq!(engagements(&mut rig), [true]);
    let other = a_rule("b.example", SpeedMode::Original, None, false);
    rig.core.publish(reverb_with(vec![other]), 20);
    assert_eq!(rig.core.mode_since(), rig.core.version(), "begun anew");
    assert!(rig.core.engaged());
    // Still the version before the rule, then the new one.
    rig.reverb_poll(30, "f1", "a.example", version);
    assert!(rig.core.engaged());
    rig.reverb_poll(500, "f1", "a.example", rig.core.version());
    rig.core.publish(reverb_with(Vec::new()), 600);
    rig.core.housekeep(700);
    assert!(rig.core.engaged());
    assert!(engagements(&mut rig).is_empty(), "never let go");
    // The common mode left: at once, as ever.
    rig.core.publish(plain(SpeedMode::Slowed), 800);
    assert!(!rig.core.engaged());
    assert_eq!(engagements(&mut rig), [false]);
}

#[test]
fn an_old_report_never_raises_the_gate_for_a_rule_that_is_new_to_the_frame() {
    let mut rig = rig();
    rig.core.publish(plain(SpeedMode::Slowed), 0);
    let version = rig.core.version();
    rig.reverb_poll(10, "f1", "a.example", version);
    assert!(!rig.core.engaged());
    let rule = |mode, reverb_on| a_rule("a.example", mode, None, reverb_on);
    let with = |rule: ResolvedRule| Snapshot {
        rules: vec![rule].into(),
        ..plain(SpeedMode::Slowed)
    };
    rig.core
        .publish(with(rule(SpeedMode::SlowedReverb, true)), 20);
    // Its player still plays without the reverb, at the version before the rule.
    let body = json(&rig.reverb_poll(30, "f1", "a.example", version));
    assert_eq!(body["mode"], "slowed_reverb");
    assert!(!rig.core.engaged());
    rig.reverb_poll(40, "f1", "a.example", rig.core.version());
    assert!(rig.core.engaged(), "the page left it to CrossFX");
    // Another mode with the reverb is new to it as well.
    let version = rig.core.version();
    rig.core.publish(with(rule(SpeedMode::Speed, true)), 50);
    rig.reverb_poll(60, "f1", "a.example", version);
    assert!(!rig.core.engaged());
    rig.reverb_poll(70, "f1", "a.example", rig.core.version());
    assert!(rig.core.engaged());
}

#[test]
fn a_frame_with_a_rule_keeps_its_reverb_whatever_the_common_mode_does() {
    let mut rig = rig();
    let rules = vec![
        a_rule("a.example", SpeedMode::SlowedReverb, None, true),
        a_rule("b.example", SpeedMode::SlowedReverb, None, true),
    ];
    let with = |mode, rules: &[ResolvedRule]| Snapshot {
        rules: rules.into(),
        ..plain(mode)
    };
    rig.core.publish(with(SpeedMode::Original, &rules), 0);
    let version = rig.core.version();
    rig.reverb_poll(10, "f1", "a.example", version);
    assert_eq!(engagements(&mut rig), [true]);
    for (at, mode) in [(20, SpeedMode::Slowed), (30, SpeedMode::SlowedReverb)] {
        rig.core.publish(with(mode, &rules), at);
        rig.reverb_poll(at + 5, "f1", "a.example", version);
        assert!(rig.core.engaged(), "{mode:?}");
    }
    rig.core.publish(with(SpeedMode::Original, &rules), 40);
    assert!(engagements(&mut rig).is_empty());
    // Its own rule gone while another keeps the reverb served: with its next report.
    rig.core.publish(with(SpeedMode::Original, &rules[1..]), 50);
    rig.reverb_poll(60, "f1", "a.example", version);
    assert!(!rig.core.engaged());
    assert_eq!(engagements(&mut rig), [false]);
    // Back, and the power off: at once.
    rig.core.publish(with(SpeedMode::Original, &rules), 70);
    rig.reverb_poll(80, "f1", "a.example", rig.core.version());
    assert!(rig.core.engaged());
    rig.core.publish(Snapshot::normal(), 90);
    assert!(!rig.core.engaged());
}

#[test]
fn a_frame_silent_since_before_its_rule_lets_the_gate_go_in_time() {
    let mut rig = rig();
    rig.core.publish(reverb_with(Vec::new()), 0);
    let version = rig.core.version();
    rig.reverb_poll(10, "f1", "a.example", version);
    // Its site is to be Normal now, and it never asks again (a closed tab).
    let rule = a_rule("a.example", SpeedMode::Original, None, false);
    rig.core.publish(reverb_with(vec![rule]), 20);
    rig.core.housekeep(10 + GATE_HOLD_MS - 1);
    assert!(rig.core.engaged());
    rig.core.housekeep(10 + GATE_HOLD_MS);
    assert!(!rig.core.engaged());
}
