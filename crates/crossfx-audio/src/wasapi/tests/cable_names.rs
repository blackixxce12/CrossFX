//! When the engine has the cable's names given (`super::super::cable_names`).

use crossfx_core::cable_names::{CableNames, Lanes, Named, OUTPUT, Stand, Wish};

use super::*;

const WISH: Wish = Wish {
    names: true,
    bare: false,
};

fn told(messages: &[AudioToUi]) -> Vec<CableNames> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::CableNames(names) => Some(names.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn nothing_is_named_before_the_app_s_word_and_then_once() {
    let [cable_in, _] = cable();
    let mut h = driver_and_cable(AudioMode::Cable);
    let named = CableNames {
        sides: vec![Named {
            id: cable_in.id.clone(),
            name: OUTPUT.to_owned(),
            adapter: cable_in.interface_name.clone(),
            direction: OUT,
            now: format!("{OUTPUT} ({})", cable_in.interface_name),
            before: cable_in.friendly_name.clone(),
            users: false,
        }],
        ..CableNames::default()
    };
    h.fake().cable_named = named.clone();
    h.start();
    h.tick(Duration::from_secs(1));
    assert_eq!(h.fake().cable_asked, []);
    h.send(UiToAudio::SetCableNames(WISH));
    let lanes = Lanes {
        output: Stand::On(cable_in.id.clone()),
        input: Stand::Unknown,
    };
    assert_eq!(h.fake().cable_asked[0], (lanes.clone(), WISH));
    let messages = h.messages();
    assert_eq!(told(&messages), [named]);
    // The list follows the new name without a word from Windows, and there it ends.
    for _ in 0..20 {
        h.tick(Duration::from_millis(500));
    }
    assert_eq!(
        h.engine
            .endpoints
            .iter()
            .filter(|e| e.description == OUTPUT)
            .count(),
        1
    );
    assert!(
        h.fake().cable_asked.len() <= 2,
        "{:?}",
        h.fake().cable_asked
    );
    assert_eq!(told(&h.messages()), []);
    // The same word again is another try.
    let asked = h.fake().cable_asked.len();
    h.send(UiToAudio::SetCableNames(WISH));
    assert_eq!(h.fake().cable_asked.len(), asked + 1);
}

#[test]
fn on_a_pc_with_no_cable_nothing_is_asked() {
    let mut h = harness();
    h.start();
    h.send(UiToAudio::SetCableNames(WISH));
    h.tick(Duration::from_secs(1));
    assert_eq!(h.fake().cable_asked, []);
    assert_eq!(told(&h.messages()), []);
}

/// The lanes the names were asked for by, in order.
fn asked(h: &mut Harness) -> Vec<Lanes> {
    std::mem::take(&mut h.fake().cable_asked)
        .into_iter()
        .map(|(lanes, _)| lanes)
        .collect()
}

fn pick_the_microphone(h: &mut Harness) {
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
}

/// The speakers on FxSound's driver or in the APO mode, the microphone on the cable: at a start its
/// lane is off until the application has seen the device, and until then nothing is known of it —
/// the name it had goes nowhere.
#[test]
fn a_start_says_nothing_of_a_microphone_that_is_not_up_yet() {
    let [cable_in, cable_out] = cable();
    let driver = driver_and_cable(AudioMode::Auto);
    let mut apo = harness_with(
        vec![speakers(), microphone(), cable_in, cable_out.clone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Apo,
            ..StartOptions::default()
        },
    );
    apo.fake().apo_probe = apo_mode::usable_probe(&[speakers().id.as_str()]);
    for mut h in [driver, apo] {
        h.start();
        h.send(UiToAudio::SetCableNames(WISH));
        for _ in 0..4 {
            h.tick(Duration::from_millis(500));
        }
        let at_the_start = Lanes {
            output: Stand::Unused,
            input: Stand::Unknown,
        };
        assert_eq!(asked(&mut h), [at_the_start]);
        pick_the_microphone(&mut h);
        h.tick(Duration::from_millis(500));
        let up = Lanes {
            output: Stand::Unused,
            input: Stand::On(cable_out.id.clone()),
        };
        assert_eq!(asked(&mut h), [up]);
        // The power off changes nothing.
        h.send(UiToAudio::SetAsDefault {
            direction: IN,
            want: false,
        });
        h.tick(Duration::from_secs(3));
        assert_eq!(asked(&mut h), []);
        // Switched off by the user: as at a start.
        h.send(UiToAudio::DetachLane(IN));
        assert_eq!(
            asked(&mut h).last().map(|lanes| lanes.input.clone()),
            Some(Stand::Unknown)
        );
    }
}

/// One cable, the speakers' in the cable mode: they listen on "CABLE In 16ch", which is what is
/// named, and the way out is no microphone.
#[test]
fn the_speakers_cable_is_named_by_the_way_in_they_listen_on() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), microphone(), cable_in, cable_16ch(), cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Cable,
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SetCableNames(WISH));
    pick_the_microphone(&mut h);
    let on = Stand::On(cable_16ch().id);
    let lanes = asked(&mut h);
    assert!(lanes.iter().all(|lanes| lanes.output == on), "{lanes:?}");
    assert_eq!(
        lanes.last().map(|lanes| lanes.input.clone()),
        Some(Stand::Unused),
        "the microphone needs a second cable"
    );
    // The speakers switched off are no other sound mode; the APO is one.
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(
        asked(&mut h).last().map(|lanes| lanes.output.clone()),
        Some(Stand::Unknown)
    );
    h.fake().apo_probe = apo_mode::usable_probe(&[speakers().id.as_str()]);
    h.send(UiToAudio::RescanDevices);
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    h.tick(Duration::from_secs(3));
    assert_eq!(
        asked(&mut h).last().map(|lanes| lanes.output.clone()),
        Some(Stand::Unused)
    );
}

/// The microphone in the APO mode: the cable's way out is called by VB-Audio's name again.
#[test]
fn a_microphone_through_the_apo_has_no_use_for_the_cable() {
    let mut h = driver_and_cable(AudioMode::Auto);
    h.fake().capture_probe = capture_mode::mic_probe(&microphone().id);
    h.start();
    h.send(UiToAudio::SetCableNames(WISH));
    pick_the_microphone(&mut h);
    let input = |h: &mut Harness| asked(h).last().map(|lanes| lanes.input.clone());
    assert_eq!(input(&mut h), Some(Stand::On(cable()[1].id.clone())));
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Apo,
    ));
    h.tick(Duration::from_millis(500));
    assert_eq!(input(&mut h), Some(Stand::Unused));
}

/// Two people signed in with two sound modes share the PC's names: the one at the screen has them.
#[test]
fn outside_the_console_session_no_name_is_touched() {
    let mut h = driver_and_cable(AudioMode::Cable);
    h.fake().console = false;
    h.start();
    h.send(UiToAudio::SetCableNames(WISH));
    h.tick(Duration::from_secs(3));
    assert_eq!(asked(&mut h), []);
}
