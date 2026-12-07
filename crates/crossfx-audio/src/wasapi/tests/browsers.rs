//! Whether a browser can be heard through CrossFX (`wasapi::browsers`).

use std::time::Duration;

use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// What the application was told since the last look.
fn told(h: &Harness) -> Vec<bool> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::BrowserAudible(audible) => Some(audible),
            _ => None,
        })
        .collect()
}

/// A lane on the FxSound device with Brave (7), Spotify (8) and Edge (9) playing into it.
fn playing() -> Harness {
    let mut h = harness();
    h.start();
    for (pid, name) in [(7, "brave.exe"), (8, "Spotify.exe"), (9, "msedge.exe")] {
        h.fake().names.insert(pid, name.to_owned());
    }
    h.fake().playing.insert(fxsound().id, vec![7, 8]);
    h.forget();
    h
}

#[test]
fn a_browser_is_looked_for_once_a_second_and_only_while_it_is_asked() {
    let mut h = playing();
    h.tick(SECOND);
    assert_eq!(h.fake().peaks_asked, 0, "nobody asked");
    h.send(UiToAudio::WatchBrowsers(true));
    assert_eq!(told(&h), [true]);
    for _ in 0..50 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!((10..=12).contains(&h.fake().peaks_asked), "once a second");
    assert_eq!(told(&h), Vec::<bool>::new(), "no change");
    // Asked anew, it is told again whatever was said before.
    h.send(UiToAudio::WatchBrowsers(true));
    assert_eq!(told(&h), [true]);
    h.send(UiToAudio::WatchBrowsers(false));
    let asked = h.fake().peaks_asked;
    h.tick(SECOND * 5);
    assert_eq!(h.fake().peaks_asked, asked);
    assert_eq!(told(&h), Vec::<bool>::new());
}

#[test]
fn only_a_browser_that_can_be_heard_counts() {
    let mut h = playing();
    h.send(UiToAudio::WatchBrowsers(true));
    assert_eq!(told(&h), [true]);
    // A paused player, or a muted tab.
    h.fake().peaks.insert(7, 0.0005);
    h.tick(SECOND);
    assert_eq!(told(&h), [false], "Spotify is no browser");
    h.fake().peaks.insert(7, 0.002);
    h.tick(SECOND);
    assert_eq!(told(&h), [true]);
    // It ends.
    h.fake().playing.insert(fxsound().id, vec![8]);
    h.tick(SECOND);
    assert_eq!(told(&h), [false]);
    // Straight to the speakers, past CrossFX.
    h.fake().playing.insert(speakers().id, vec![7]);
    h.tick(SECOND);
    assert_eq!(told(&h), Vec::<bool>::new());
    // With no lane nothing goes through CrossFX.
    h.fake().playing.insert(fxsound().id, vec![7]);
    h.tick(SECOND);
    assert_eq!(told(&h), [true]);
    h.send(UiToAudio::DetachLane(OUT));
    h.tick(SECOND);
    assert_eq!(told(&h), [false]);
}

#[test]
fn a_browser_in_a_call_does_not_count_and_another_one_does() {
    let mut h = playing();
    h.fake().playing.insert(microphone().id, vec![7]);
    h.send(UiToAudio::WatchBrowsers(true));
    assert_eq!(told(&h), [false], "Brave records from the microphone");
    h.fake().playing.insert(fxsound().id, vec![7, 9]);
    h.tick(SECOND);
    assert_eq!(told(&h), [true], "Edge does not");
}
