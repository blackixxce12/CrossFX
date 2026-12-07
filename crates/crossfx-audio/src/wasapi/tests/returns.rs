//! A device that vanishes, at sleep or with its monitor, and comes back (`super::super::returns`,
//! `crate::devices::Away`); which device a blind start takes (`super::super::likely`); and the
//! three old findings about defaults on a cable at the start.

use super::super::returns::WAKE_WAIT;
use super::*;

/// The monitor's audio, over HDMI or `DisplayPort`.
fn monitor() -> Endpoint {
    Endpoint {
        form_factor: Some(9),
        ..endpoint(
            "{0.0.0.00000000}.{monitor}",
            OUT,
            "DELL U2723QE (NVIDIA High Definition Audio)",
            "DELL U2723QE",
            "NVIDIA High Definition Audio",
        )
    }
}

fn bluetooth() -> Endpoint {
    Endpoint {
        enumerator: "BTHENUM".to_owned(),
        form_factor: Some(5),
        ..endpoint(
            "{0.0.0.00000000}.{bt}",
            OUT,
            "Headphones (BT)",
            "Headphones",
            "BT",
        )
    }
}

fn plays(to: &Endpoint) -> Did {
    Did::Started(OUT, fxsound().id, to.id.clone())
}

fn started(h: &Harness) -> Vec<Did> {
    h.did()
        .into_iter()
        .filter(|did| matches!(did, Did::Started(OUT, ..)))
        .collect()
}

impl Harness {
    /// `endpoint` goes, and the output lane's stream with it when it is on it.
    fn unplug(&mut self, endpoint: &Endpoint) {
        self.fake()
            .endpoints
            .retain(|listed| listed.id != endpoint.id);
        let on = self.engine.lanes.output.stream.as_ref();
        if on.is_some_and(|stream| stream.plan().render == endpoint.id)
            && let Some((ended, outcome)) = self.fake().ended.output.clone()
        {
            *outcome.lock().expect("the outcome") = Outcome::DeviceGone;
            ended.store(true, std::sync::atomic::Ordering::Release);
            self.engine.tick(self.now);
        }
        self.event(Event::Devices);
    }

    fn plug(&mut self, endpoint: &Endpoint) {
        self.fake().endpoints.push(endpoint.clone());
        self.event(Event::Devices);
    }

    /// Time passes, tick by tick.
    fn pass(&mut self, time: Duration) {
        let until = self.now + time;
        while self.now < until {
            self.tick(SUPERVISOR_PERIOD);
        }
    }

    fn sleep(&mut self, asleep: bool) {
        self.send(UiToAudio::SystemSleeping(asleep));
    }

    fn pick(&mut self, endpoint: &Endpoint) {
        self.send(UiToAudio::SelectDevice {
            node_name: endpoint.id.clone(),
            direction: OUT,
        });
    }

    fn errors(&self) -> Vec<AudioToUi> {
        self.messages()
            .into_iter()
            .filter(|message| {
                matches!(
                    message,
                    AudioToUi::Error { .. } | AudioToUi::Attached { .. }
                )
            })
            .collect()
    }
}

/// The speakers, FxSound's driver and `on` — picked by hand, and ranked below the speakers when
/// there is a ranking — with the output lane on `on`, and nothing logged yet.
fn playing_to(on: &Endpoint, ranked: bool) -> Harness {
    let names = if ranked {
        vec![speakers().id, usb_headset().id, on.id.clone()]
    } else {
        Vec::new()
    };
    let mut h = harness_with(
        vec![speakers(), fxsound(), on.clone(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_priority: DevicePriority {
                names,
                new_devices_first: false,
            },
            ..StartOptions::default()
        },
    );
    h.start();
    h.pick(on);
    assert_eq!(started(&h).last(), Some(&plays(on)));
    h.pass(WAKE_WAIT);
    h.forget();
    h
}

#[test]
fn a_monitor_gone_just_before_the_sleep_and_back_after_it_never_moves_the_lane() {
    for (ranked, before, back_after) in [
        (true, 1000, 0),
        (false, 1000, 0),
        (true, 200, 3000),
        (false, 2000, 4800),
    ] {
        let mut h = playing_to(&monitor(), ranked);
        h.unplug(&monitor());
        h.pass(Duration::from_millis(before));
        h.sleep(true);
        h.pass(Duration::from_secs(5));
        if back_after == 0 {
            h.plug(&monitor());
        }
        h.sleep(false);
        if back_after > 0 {
            h.pass(Duration::from_millis(back_after));
            assert_eq!(h.did(), [], "silent, no default moved: {ranked}");
            assert_eq!(h.errors(), [], "nothing said");
            h.plug(&monitor());
        }
        h.pass(Duration::from_secs(10));
        assert_eq!(h.did(), [plays(&monitor())], "{ranked} {before}");
        assert_eq!(h.errors(), []);
    }
}

#[test]
fn a_monitor_gone_for_good_leaves_the_lane_silent_for_the_hold_and_no_longer() {
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(RETURN_WAIT - SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "no stream, no default moved");
    assert_eq!(h.errors(), []);
    assert_eq!(
        h.engine.memory.output.most_recent_playback,
        monitor().id,
        "nothing committed"
    );
    h.pass(SUPERVISOR_PERIOD * 2);
    assert_eq!(h.did(), [plays(&speakers())], "the claim was kept");
}

#[test]
fn a_monitor_s_stream_that_ends_before_the_list_says_so_is_no_error() {
    let mut h = playing_to(&monitor(), true);
    h.fake().refuse_streams = true;
    h.fake().refused_with = AudioError::DeviceNotPresent;
    let (ended, outcome) = h.fake().ended.output.clone().expect("a stream");
    *outcome.lock().expect("the outcome") = Outcome::DeviceGone;
    ended.store(true, std::sync::atomic::Ordering::Release);
    h.pass(Duration::from_secs(1));
    h.fake().refuse_streams = false;
    h.unplug(&monitor());
    h.pass(Duration::from_secs(1));
    assert_eq!(h.errors(), []);
    assert_eq!(started(&h), []);
    h.plug(&monitor());
    h.pass(Duration::from_secs(1));
    assert_eq!(started(&h), [plays(&monitor())]);
}

#[test]
fn the_only_device_gone_is_reported_once_the_hold_is_up() {
    let mut h = playing_to(&monitor(), true);
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != speakers().id);
    h.unplug(&monitor());
    h.pass(RETURN_WAIT - SUPERVISOR_PERIOD);
    assert_eq!(h.errors(), []);
    h.pass(SUPERVISOR_PERIOD * 2);
    assert!(h.errors().contains(&AudioToUi::Error {
        direction: Some(OUT),
        message: AudioError::NoOutputDevices.to_string(),
    }));
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&monitor())]);
}

#[test]
fn a_monitor_off_for_an_hour_has_the_lane_back() {
    for ranked in [true, false] {
        let mut h = playing_to(&monitor(), ranked);
        h.unplug(&monitor());
        h.pass(Duration::from_secs(5));
        h.tick(Duration::from_secs(3600));
        h.plug(&monitor());
        assert_eq!(started(&h), [plays(&speakers()), plays(&monitor())]);
    }
}

#[test]
fn a_headset_pulled_moves_the_lane_at_once_and_has_it_back() {
    for headset in [usb_headset(), bluetooth()] {
        let mut h = playing_to(&headset, true);
        h.unplug(&headset);
        assert_eq!(started(&h), [plays(&speakers())], "at once");
        h.pass(Duration::from_secs(60));
        h.plug(&headset);
        assert_eq!(started(&h), [plays(&speakers()), plays(&headset)]);
    }
}

#[test]
fn a_dock_s_device_gone_with_the_sleep_is_waited_for_and_only_once() {
    let dock = usb_headset();
    // Gone during the sleep, back 4 s after the wake.
    let mut h = playing_to(&dock, true);
    h.sleep(true);
    h.unplug(&dock);
    h.forget();
    h.sleep(false);
    h.pass(Duration::from_secs(4));
    assert_eq!(started(&h), []);
    h.plug(&dock);
    assert_eq!(started(&h), [plays(&dock)]);

    // Gone 8 s before it: the speakers played meanwhile, and do not after the wake.
    let mut h = playing_to(&dock, true);
    h.unplug(&dock);
    h.pass(Duration::from_secs(8));
    h.sleep(true);
    h.forget();
    h.sleep(false);
    h.pass(Duration::from_secs(4));
    assert_eq!(started(&h), []);
    // It does not come: the speakers, and the next wake does not wait for it.
    h.pass(Duration::from_secs(2));
    assert_eq!(started(&h), [plays(&speakers())]);
    h.sleep(true);
    h.forget();
    h.sleep(false);
    assert_eq!(started(&h), [plays(&speakers())]);
    // It still has its lane back.
    h.plug(&dock);
    assert_eq!(started(&h), [plays(&speakers()), plays(&dock)]);

    // Gone a minute before it: no wait.
    let mut h = playing_to(&dock, true);
    h.unplug(&dock);
    h.pass(Duration::from_secs(60));
    h.sleep(true);
    h.forget();
    h.sleep(false);
    assert_eq!(started(&h), [plays(&speakers())]);

    // There at the wake, gone a second later, back two seconds after that.
    let mut h = playing_to(&dock, true);
    h.sleep(true);
    h.sleep(false);
    h.pass(Duration::from_secs(1));
    h.forget();
    h.unplug(&dock);
    h.pass(Duration::from_secs(2));
    h.plug(&dock);
    assert_eq!(started(&h), [plays(&dock)]);
}

#[test]
fn a_monitor_gone_long_before_the_sleep_is_waited_for_after_it() {
    // Modern Standby: the monitor goes minutes before the suspend.
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.tick(Duration::from_secs(600));
    h.sleep(true);
    h.forget();
    // A wake cut short by another sleep spends nothing.
    h.sleep(false);
    h.pass(Duration::from_secs(1));
    h.sleep(true);
    h.sleep(false);
    h.pass(Duration::from_millis(4600));
    assert_eq!(started(&h), []);
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&monitor())]);
}

#[test]
fn a_pick_the_power_and_the_lane_s_switch_end_a_wait_at_once() {
    for wake in [false, true] {
        let waiting = || {
            let mut h = playing_to(&monitor(), true);
            if wake {
                h.sleep(true);
            }
            h.unplug(&monitor());
            if wake {
                h.forget();
                h.sleep(false);
            }
            h.pass(Duration::from_secs(1));
            assert_eq!(started(&h), []);
            assert!(h.engine.lanes.output.waiting);
            h
        };
        let mut h = waiting();
        h.pick(&speakers());
        assert_eq!(started(&h), [plays(&speakers())]);
        h.plug(&monitor());
        assert_eq!(started(&h), [plays(&speakers())], "the pick stands");

        let mut h = waiting();
        h.send(UiToAudio::SetAsDefault {
            direction: OUT,
            want: false,
        });
        assert_eq!(h.defaults(OUT), all_roles(&speakers().id), "given back");
        assert!(!h.engine.lanes.output.waiting);
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));

        let mut h = waiting();
        h.send(UiToAudio::DetachLane(OUT));
        assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
        h.plug(&monitor());
        assert_eq!(started(&h), []);

        let mut h = waiting();
        h.engine.shutdown();
        assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    }
}

#[test]
fn another_pick_or_a_better_ranked_arrival_meanwhile_keeps_the_lane() {
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.pick(&speakers());
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&speakers())]);

    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.plug(&usb_headset());
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&speakers())]);
}

#[test]
fn the_desktop_s_pick_meanwhile_keeps_the_lane_and_ends_the_hold() {
    let mut h = playing_to(&monitor(), false);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(1));
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(speakers().id));
    }
    h.burst(playback_default_changed(&speakers().id).collect::<Vec<_>>());
    assert_eq!(started(&h), [plays(&speakers())]);
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&speakers())]);
}

#[test]
fn of_two_devices_away_each_has_the_lane_back_and_the_first_for_good() {
    let dock = usb_headset();
    let mut h = playing_to(&monitor(), true);
    h.plug(&dock);
    h.pick(&monitor());
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != speakers().id);
    h.fake().endpoints.push(headphones());
    h.event(Event::Devices);
    h.forget();
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.unplug(&dock);
    h.pass(Duration::from_secs(5));
    h.plug(&dock);
    h.pass(Duration::from_secs(5));
    h.plug(&monitor());
    assert_eq!(
        started(&h),
        [
            plays(&dock),
            plays(&headphones()),
            plays(&dock),
            plays(&monitor())
        ]
    );
}

#[test]
fn the_original_fxsound_and_the_console_come_before_a_wait() {
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.event(Event::Session(fxsound().id));
    assert!(!h.engine.lanes.output.waiting && h.engine.lanes.output.held);

    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.fake().console = false;
    h.event(Event::Console);
    assert!(!h.engine.lanes.output.waiting);
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id), "given back");
}

#[test]
fn a_device_back_that_does_not_open_never_silences_the_lane_and_has_it_once_it_does() {
    for (device, error) in [
        (monitor(), AudioError::DeviceNotPresent),
        (bluetooth(), AudioError::DeviceUnavailable),
    ] {
        let mut h = playing_to(&device, true);
        h.unplug(&device);
        h.pass(Duration::from_secs(5));
        h.forget();
        h.fake().refuses = Some(device.id.clone());
        h.fake().refused_with = error;
        h.plug(&device);
        // In the same beat as the refusal, and with no error.
        let stopped = Did::Stopped(OUT, Duration::ZERO);
        assert_eq!(h.did(), [stopped, plays(&speakers())], "no default moved");
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        h.pass(Duration::from_secs(4));
        assert_eq!(h.errors(), []);
        // It works since second 4, and is tried again before second 7.
        h.fake().refuses = None;
        h.forget();
        h.pass(Duration::from_secs(3));
        assert_eq!(started(&h), [plays(&device)], "{}", device.friendly_name);
    }
}

#[test]
fn a_device_that_never_opens_is_tried_a_few_times_and_again_when_asked() {
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.forget();
    h.fake().refuses = Some(monitor().id);
    h.plug(&monitor());
    h.pass(Duration::from_secs(600));
    assert_eq!(started(&h), vec![plays(&speakers()); 6]);
    assert_eq!(h.errors(), []);
    h.fake().refuses = None;
    h.forget();
    h.pass(Duration::from_secs(60));
    assert_eq!(started(&h), []);
    h.send(UiToAudio::Restart);
    assert_eq!(started(&h), [plays(&monitor())]);
    // A pick of the user's is tried until it opens, as ever, and an error says why it does not.
    let mut h = playing_to(&monitor(), true);
    h.unplug(&monitor());
    h.pass(Duration::from_secs(5));
    h.fake().refuses = Some(monitor().id);
    h.plug(&monitor());
    h.forget();
    h.pick(&monitor());
    assert_eq!(started(&h), []);
    assert!(!h.errors().is_empty());
    h.fake().refuses = None;
    h.pass(Duration::from_secs(1));
    assert_eq!(started(&h), [plays(&monitor())]);
}

#[test]
fn a_dock_s_outputs_that_go_one_event_apart_come_back_as_one() {
    let dock = usb_headset();
    let mut h = playing_to(&monitor(), true);
    h.plug(&dock);
    h.pick(&monitor());
    h.pass(Duration::from_secs(60));
    h.forget();
    h.unplug(&dock);
    h.pass(Duration::from_millis(200));
    h.unplug(&monitor());
    h.pass(Duration::from_secs(60));
    h.plug(&dock);
    h.pass(Duration::from_secs(2));
    h.plug(&monitor());
    assert_eq!(started(&h), [plays(&speakers()), plays(&monitor())]);
}

#[test]
fn a_wake_with_nobody_there_does_not_spend_the_wait_for_the_monitor() {
    for attended in [false, true] {
        let mut h = playing_to(&monitor(), true);
        h.sleep(true);
        h.unplug(&monitor());
        // 03:00, Windows' own, the screen off.
        h.sleep(false);
        h.pass(Duration::from_secs(120));
        assert_eq!(started(&h), [plays(&speakers())]);
        h.fake().idle = Some(Duration::from_secs(if attended { 60 } else { 6 * 3600 }));
        h.sleep(true);
        h.forget();
        // The morning: the monitor needs 3 s.
        h.sleep(false);
        h.pass(Duration::from_secs(3));
        let speakers_first: &[Did] = if attended { &[plays(&speakers())] } else { &[] };
        assert_eq!(started(&h), speakers_first);
        h.plug(&monitor());
        assert_eq!(started(&h).last(), Some(&plays(&monitor())));
    }
}

#[test]
fn the_microphone_lane_waits_after_a_wake_and_has_its_microphone_back() {
    let [cable_in, cable_out] = cable();
    let usb = headset_microphone();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            usb.clone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            input_priority: DevicePriority {
                names: vec![microphone().id, usb.id.clone()],
                new_devices_first: false,
            },
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: usb.id.clone(),
        direction: IN,
    });
    h.record_from(&cable_out.id);
    h.sleep(true);
    h.unplug(&usb);
    h.forget();
    h.sleep(false);
    h.pass(Duration::from_secs(4));
    let microphones = |h: &Harness| {
        h.did()
            .into_iter()
            .filter(|did| matches!(did, Did::Started(IN, ..)))
            .collect::<Vec<_>>()
    };
    assert_eq!(microphones(&h), []);
    h.plug(&usb);
    assert_eq!(
        microphones(&h),
        [Did::Started(IN, usb.id.clone(), cable_in.id.clone())]
    );
}

#[test]
fn the_canceller_s_far_device_is_kept_through_a_hold() {
    let [cable_in, cable_out] = cable();
    for back in [true, false] {
        let mut h = playing_to(&monitor(), true);
        h.fake()
            .endpoints
            .extend([cable_in.clone(), cable_out.clone()]);
        h.event(Event::Devices);
        h.send(UiToAudio::SetEchoCancel(true));
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        h.record_from(&cable_out.id);
        let far = |h: &Harness| {
            let stream = h.engine.lanes.input.stream.as_ref();
            stream.and_then(|stream| stream.plan().echo.as_ref().map(|echo| echo.far.clone()))
        };
        assert_eq!(far(&h), Some(monitor().id));
        h.pass(Duration::from_secs(1));
        h.forget();
        h.unplug(&monitor());
        h.pass(Duration::from_secs(2));
        assert_eq!(h.did(), [], "neither lane restarts");
        if back {
            h.plug(&monitor());
            h.pass(Duration::from_secs(2));
            assert_eq!(h.did(), [plays(&monitor())]);
        } else {
            h.pass(Duration::from_secs(2));
            assert_eq!(far(&h), Some(speakers().id));
        }
    }
}

// ---- the first start's guess -----------------------------------------------------------------

/// A USB microphone's headphone jack and the microphone, whose names come before the speakers'.
fn usb_microphone() -> [Endpoint; 2] {
    [
        (OUT, "{0.0.0.00000000}.{jack}", "Динамики (2- fifine)", 1),
        (IN, "{0.0.1.00000000}.{fifine}", "Микрофон (2- fifine)", 4),
    ]
    .map(|(direction, id, name, form)| Endpoint {
        enumerator: "USB".to_owned(),
        container: Some("fifine".to_owned()),
        form_factor: Some(form),
        ..endpoint(id, direction, name, name, "2- fifine")
    })
}

/// The first start beside a running original FxSound: the default on its device, nothing known.
fn beside_the_original(calls: &str) -> Harness {
    let [jack, mic] = usb_microphone();
    let mut h = harness_with(
        vec![jack, monitor(), usb_headset(), speakers(), fxsound(), mic],
        playback_on(&fxsound().id, calls),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.fake().names = [(12364, "FxSound.exe"), (7, "game.exe")]
        .map(|(pid, name)| (pid, name.to_owned()))
        .into();
    h
}

#[test]
fn a_blind_start_takes_the_likeliest_device_and_lists_it_first() {
    let [jack, _] = usb_microphone();
    let guess = |mut h: Harness| {
        h.start();
        let listed = h.messages().into_iter().find_map(|message| match message {
            AudioToUi::Devices(devices) => devices.first().map(|device| device.name.clone()),
            _ => None,
        });
        assert!(h.engine.lanes.output.blind);
        assert_eq!(listed, h.engine.lanes.output.target, "the list's first");
        h.engine.lanes.output.target.clone().expect("a device")
    };
    assert_eq!(guess(beside_the_original(&fxsound().id)), speakers().id);
    let mut h = beside_the_original(&fxsound().id);
    h.fake().last_defaults = [(monitor().id, 5), (jack.id.clone(), 3)].into();
    assert_eq!(guess(h), monitor().id);
    let mut h = beside_the_original(&usb_headset().id);
    h.fake().last_defaults = [(monitor().id, 5)].into();
    assert_eq!(guess(h), usb_headset().id);
    let mut h = beside_the_original(&usb_headset().id);
    h.fake().playing = [(jack.id.clone(), vec![12364]), (monitor().id, vec![7])].into();
    assert_eq!(guess(h), jack.id);
}

#[test]
fn the_settings_remembered_default_still_replaces_the_guess() {
    let mut h = beside_the_original(&fxsound().id);
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: monitor().id,
        input: String::new(),
    });
    assert_eq!(h.engine.lanes.output.target, Some(monitor().id));
    // A list of the user's decides whatever the guess would be.
    let [jack, _] = usb_microphone();
    let mut h = beside_the_original(&fxsound().id);
    h.send(UiToAudio::SetDevicePriority {
        direction: OUT,
        names: vec![jack.id.clone(), speakers().id],
        new_devices_first: false,
    });
    h.start();
    assert_eq!(h.engine.lanes.output.target, Some(jack.id));
}

// ---- defaults on a cable at the start ----------------------------------------------------------

#[test]
fn a_cable_saved_as_the_lane_s_device_is_the_user_s_before_the_app_announces_it() {
    // v3-saved-device-evidence-arrives-late: the calls' role on the cable the user picked in
    // CrossFX was moved off it after the app's first word, the seed, and before its second.
    let [cable_in, cable_out] = cable();
    for saved in [true, false] {
        let mut h = harness_with(
            vec![
                speakers(),
                fxsound(),
                microphone(),
                cable_in.clone(),
                cable_out.clone(),
            ],
            all_roles(&cable_in.id),
            all_roles(&microphone().id),
            &StartOptions {
                output_device: if saved {
                    cable_in.id.clone()
                } else {
                    String::new()
                },
                ..StartOptions::default()
            },
        );
        h.start();
        h.send(UiToAudio::SeedRememberedDefaults {
            output: speakers().id,
            input: String::new(),
        });
        let calls = if saved {
            cable_in.id.clone()
        } else {
            speakers().id
        };
        assert_eq!(
            h.defaults(OUT).get(Role::Communications),
            Some(calls.as_str())
        );
    }
}

#[test]
fn a_default_windows_gives_a_cable_just_after_the_start_is_no_pick() {
    // v3-start-race-recorded-as-users: CrossFX starts right after a cable was installed.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.tick(Duration::from_millis(300));
    h.forget();
    for &role in Role::claimed_by(OUT) {
        h.fake()
            .defaults
            .output
            .set(role, Some(cable_in.id.clone()));
    }
    h.burst(playback_default_changed(&cable_in.id).collect::<Vec<_>>());
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. }))
    );
    assert_eq!(started(&h), []);
    assert_eq!(
        h.fake().users_cables,
        PerDirection::default(),
        "not recorded as the user's"
    );
}

#[test]
fn a_default_is_never_put_back_on_a_claim_s_endpoint_that_is_gone() {
    // v3-put-back-to-vanished-claim-endpoint: FxSound's device goes, Windows drops the playback
    // roles on the microphone lane's cable, and that lane's rules run before the speakers'.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.pass(PICK_WAIT);
    h.forget();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    for &role in Role::claimed_by(OUT) {
        h.fake()
            .defaults
            .output
            .set(role, Some(cable_in.id.clone()));
    }
    let mut events = vec![Event::Devices];
    events.extend(playback_default_changed(&cable_in.id));
    h.burst(events);
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(_, id, _) if *id == fxsound().id)),
        "{:?}",
        h.did()
    );
}
