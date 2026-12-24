//! When the engine has the cable's names given (`super::super::cable_names`).

use crossfx_core::cable_names::{CableNames, Lanes, Named, OUTPUT, Wish};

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
        output: Some(cable_in.id.clone()),
        input: None,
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

#[test]
fn a_cable_no_lane_stands_on_is_not_given_as_one_s() {
    // FxSound's driver for the speakers, the microphone off.
    let mut h = driver_and_cable(AudioMode::Auto);
    h.start();
    h.send(UiToAudio::SetCableNames(WISH));
    assert!(
        h.fake()
            .cable_asked
            .iter()
            .all(|(lanes, _)| *lanes == Lanes::default())
    );
    assert_eq!(told(&h.messages()), []);
}
