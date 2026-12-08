//! "Level" and the low real device against the fake system: a mixer of numbers in memory. Nothing
//! here reads or writes a volume of the machine.

use crossfx_core::quiet_output::{Found, Levelled};

use super::super::levelling::{EndpointLevel, LevelWrite, TOLERANCE, plan};
use super::*;

const BEAT: Duration = Duration::from_millis(200);

/// What the fake's slider shows at `level`: 20 % is 24 dB below the highest, as on the owner's
/// Realtek device.
fn slider(level: f32, lowest: f32, highest: f32) -> f32 {
    if level <= lowest {
        0.0
    } else {
        10.0_f32.powf((level - highest) / 34.3)
    }
}

/// An endpoint of two channels between `lowest` and `highest`, its slider at `percent`.
fn at(percent: f32, lowest: f32, highest: f32) -> EndpointLevel {
    let level = (highest + 34.3 * (percent / 100.0).log10()).max(lowest);
    EndpointLevel {
        muted: false,
        scalar: slider(level, lowest, highest),
        master: level,
        channels: vec![level; 2],
        lowest,
        highest,
        own: false,
    }
}

/// The volumes of the fake's endpoints, for [`System::endpoint_level`] and the watches.
#[derive(Debug, Default)]
pub(super) struct Mixer {
    pub(super) devices: HashMap<String, EndpointLevel>,
    /// Every write, in order, refused ones too.
    writes: Vec<(String, LevelWrite)>,
    /// The writes that are refused, and the ones that are taken and do nothing, by their number.
    refused: Vec<usize>,
    ignored: Vec<usize>,
    /// Channel writes set the first channel and then fail.
    half: bool,
    /// The watches' gains cannot be read.
    pub(super) unreadable: bool,
    /// Who plays to a device cannot be told.
    pub(super) untold: bool,
    /// How long telling it takes.
    pub(super) slow: Duration,
}

impl Mixer {
    pub(super) fn write(&mut self, id: &str, write: &LevelWrite) -> Result<(), AudioError> {
        let number = self.writes.len();
        self.writes.push((id.to_owned(), write.clone()));
        let device = self
            .devices
            .get_mut(id)
            .filter(|_| !self.refused.contains(&number));
        let Some(device) = device else {
            return Err(AudioError::DeviceUnavailable);
        };
        if self.ignored.contains(&number) {
            return Ok(());
        }
        let range = device.lowest..=device.highest;
        match write {
            LevelWrite::Master(level) => {
                assert!(range.contains(level), "{id}: {level}");
                let by = level - device.master;
                for channel in &mut device.channels {
                    *channel += by;
                }
            }
            LevelWrite::Channels(levels) => {
                assert_eq!(levels.len(), device.channels.len());
                assert!(
                    levels.iter().all(|level| range.contains(level)),
                    "{levels:?}"
                );
                if self.half {
                    device.channels[0] = levels[0];
                    device.master = levels[0];
                    return Err(AudioError::DeviceUnavailable);
                }
                device.channels.clone_from(levels);
            }
        }
        device.master = device.channels.iter().copied().fold(f32::MIN, f32::max);
        device.scalar = slider(device.master, device.lowest, device.highest);
        Ok(())
    }
}

pub(super) fn gain(level: &EndpointLevel) -> f32 {
    com::gain_of(level.muted, level.scalar, level.master)
}

struct Desk {
    h: Harness,
    mixer: Arc<std::sync::Mutex<Mixer>>,
}

impl Desk {
    /// The FxSound device at `virtual_percent` over the speakers at `real_percent`, the headphones
    /// at 30 %, the lane playing to the speakers.
    fn new(virtual_percent: f32, real_percent: f32) -> Self {
        Self::with(
            at(virtual_percent, -96.0, 0.0),
            at(real_percent, -65.0, 0.0),
        )
    }

    fn with(virtual_device: EndpointLevel, real: EndpointLevel) -> Self {
        let mut h = harness_with(
            vec![speakers(), headphones(), fxsound(), microphone()],
            all_roles(&speakers().id),
            all_roles(&microphone().id),
            &StartOptions::default(),
        );
        h.fake().gain = None;
        let mixer = Arc::clone(&h.fake().mixer);
        {
            let mut mixer = mixer.lock().expect("the mixer");
            mixer.devices.insert(fxsound().id, virtual_device);
            mixer.devices.insert(speakers().id, real);
            mixer.devices.insert(headphones().id, at(30.0, -65.0, 0.0));
        }
        h.start();
        Self { h, mixer }
    }

    fn mixer(&self) -> std::sync::MutexGuard<'_, Mixer> {
        self.mixer.lock().expect("the mixer")
    }

    fn level(&self, id: &str) -> EndpointLevel {
        self.mixer().devices[id].clone()
    }

    fn set(&self, id: &str, level: EndpointLevel) {
        self.mixer().devices.insert(id.to_owned(), level);
    }

    /// Both devices, as they stand.
    fn both(&self) -> [EndpointLevel; 2] {
        [self.level(&fxsound().id), self.level(&speakers().id)]
    }

    /// What is heard of a channel at 0 dBFS, with the lane's gain as its stream has it.
    fn heard(&self) -> f32 {
        let stream = self.h.engine.lanes.output.stream.as_ref().expect("plays");
        20.0 * stream.shared().gain().log10() + self.level(&speakers().id).master
    }

    fn click(&mut self) {
        self.h.send(UiToAudio::LevelOutput(speakers().id));
    }

    fn select(&mut self, device: &Endpoint) {
        self.h.send(UiToAudio::SelectDevice {
            node_name: device.id.clone(),
            direction: OUT,
        });
        self.play(1.0, 0.3);
        let stream = self.h.engine.lanes.output.stream.as_ref().expect("plays");
        assert_eq!(stream.plan().render, device.id);
    }

    /// The lane's stream stops, and starts again on the same devices.
    fn start_again(&mut self) {
        for want in [false, true] {
            self.h.send(UiToAudio::SetAsDefault {
                direction: OUT,
                want,
            });
        }
        self.play(0.4, 0.3);
    }

    /// Windows makes the FxSound device anew, at 100 %.
    fn made_anew(&mut self) -> Endpoint {
        let mut anew = fxsound();
        "{0.0.0.00000000}.{anew}".clone_into(&mut anew.id);
        self.set(&anew.id, at(100.0, -96.0, 0.0));
        self.h.fake().endpoints = vec![speakers(), headphones(), anew.clone(), microphone()];
        self.h.event(Event::Devices);
        self.play(4.0, 0.3);
        let stream = self.h.engine.lanes.output.stream.as_ref().expect("plays");
        assert_eq!(stream.plan().capture, anew.id);
        anew
    }

    fn play(&mut self, seconds: f32, peak: f32) {
        for _ in 0..(seconds / BEAT.as_secs_f32()).round() as usize {
            if let Some(stream) = self.h.engine.lanes.output.stream.as_ref() {
                stream.shared().heard(&[peak]);
            }
            self.h.tick(BEAT);
        }
    }

    fn outcomes(&self) -> Vec<Levelled> {
        let outcome = |message| match message {
            AudioToUi::Levelled { outcome, .. } => Some(outcome),
            _ => None,
        };
        self.h.messages().into_iter().filter_map(outcome).collect()
    }

    fn last_told(&self) -> Option<RealOutput> {
        let output = |message| match message {
            AudioToUi::RealOutput(output) => Some(output),
            _ => None,
        };
        let told: Vec<_> = self.h.messages().into_iter().filter_map(output).collect();
        told.into_iter().next_back().flatten()
    }

    fn written(&self) -> Vec<String> {
        self.mixer()
            .writes
            .iter()
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn kept(&mut self) -> Option<f32> {
        self.h.fake().levels.other.as_ref().map(|left| left.scalar)
    }
}

#[test]
fn the_decibels_are_added_and_the_real_device_goes_to_its_full_level() {
    for (virtual_percent, real_percent) in [(100.0, 20.0), (50.0, 40.0), (10.0, 5.0)] {
        let (v, r) = (
            at(virtual_percent, -96.0, 0.0),
            at(real_percent, -65.0, 0.0),
        );
        let plan = plan(&v, &r).expect("a plan");
        assert!((plan.virtual_db - (v.master + r.master)).abs() < 1e-3);
        assert_eq!(plan.real, LevelWrite::Master(0.0));
    }
    let sum = plan(&at(100.0, -96.0, 0.0), &at(20.0, -65.0, 0.0)).expect("a plan");
    assert!((sum.virtual_db + 23.97).abs() < 0.05, "{sum:?}");

    // To +12 dB: 0 dB, and no more.
    let hot = at(20.0, -65.0, 12.0);
    let up = plan(&at(100.0, -96.0, 0.0), &hot).expect("a plan");
    assert_eq!(up.real, LevelWrite::Master(0.0));
    assert!((up.virtual_db - hot.master).abs() < 1e-3);
    // Highest at -6 dB: what stays there is not taken from the virtual device.
    let low = at(20.0, -65.0, -6.0);
    let up = plan(&at(100.0, -96.0, 0.0), &low).expect("a plan");
    assert_eq!(up.real, LevelWrite::Master(-6.0));
    assert!((up.virtual_db - (low.master + 6.0)).abs() < 1e-3);
    // A virtual device above 0 dB plays at unity.
    let up = plan(&at(100.0, -96.0, 6.0), &at(20.0, -65.0, 0.0)).expect("a plan");
    assert!((up.virtual_db - sum.virtual_db).abs() < 1e-3);

    // Below what the virtual device can be set to, and nothing to level.
    let shallow = at(50.0, -20.0, 0.0);
    assert_eq!(
        plan(&shallow, &at(20.0, -65.0, 0.0)),
        Err(Levelled::TooQuiet)
    );
    let full = at(99.0, -65.0, 0.0);
    assert_eq!(plan(&at(50.0, -96.0, 0.0), &full), Err(Levelled::Failed));
    let muted = EndpointLevel {
        muted: true,
        ..at(20.0, -65.0, 0.0)
    };
    assert_eq!(plan(&at(50.0, -96.0, 0.0), &muted), Err(Levelled::Failed));
}

#[test]
fn the_virtual_device_goes_down_first_and_nothing_is_ever_louder() {
    for (virtual_percent, real_percent) in [(100.0, 20.0), (50.0, 40.0), (10.0, 5.0)] {
        // Windows' notifications: none, as they were made, and the real device's first.
        for order in 0..3 {
            let mut desk = Desk::new(virtual_percent, real_percent);
            let before = desk.heard();
            desk.click();
            assert_eq!(desk.written(), [fxsound().id]);
            assert!(
                desk.heard() <= before - 5.0,
                "lowered, and the lane with it"
            );
            let events = [Event::Volume(OUT), Event::RealVolume];
            for at in 0..4 {
                if order > 0 {
                    desk.h.event(events[(at + order) % 2].clone());
                }
                assert!(desk.heard() <= before + TOLERANCE);
                if at == 0 {
                    desk.play(0.2, 0.3);
                    assert_eq!(desk.written(), [fxsound().id], "what was made plays out");
                }
                desk.play(0.2, 0.3);
            }
            assert_eq!(desk.written(), [fxsound().id, speakers().id]);
            assert_eq!(desk.outcomes(), [Levelled::Done]);
            assert!((desk.heard() - before).abs() < 0.1);
            assert_eq!(desk.level(&speakers().id).master, 0.0);
            // A second click has nothing to do.
            desk.click();
            assert_eq!(desk.outcomes(), [Levelled::Failed]);
            assert_eq!(desk.written().len(), 2);
        }
    }
}

#[test]
fn the_level_left_is_crossfx_s_own_and_never_the_original_s_mirror() {
    // The sum of 100 % and 20 % is 20 %, the real device's own level.
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    let left = desk.kept().expect("kept at once");
    assert!((left - 0.2).abs() < 0.01, "{left}");
    desk.play(1.0, 0.3);
    let both = desk.both();
    let scalars: Vec<_> = both.iter().map(|level| level.scalar).collect();
    for (id, scalar) in [fxsound().id, speakers().id].into_iter().zip(scalars) {
        desk.h.fake().scalars.insert(id, scalar);
    }
    desk.h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    desk.h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    assert!(desk.h.fake().scalar_writes.is_empty());
    assert_eq!(desk.both(), both, "and nothing is put back later");
}

#[test]
fn the_channels_keep_their_distance() {
    let mut left = at(20.0, -65.0, 0.0);
    left.channels[1] -= 7.5;
    let mut desk = Desk::with(at(100.0, -96.0, 0.0), left);
    desk.click();
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Done]);
    let real = desk.level(&speakers().id);
    assert!(real.channels[0].abs() < 1e-3);
    assert!((real.channels[1] + 7.5).abs() < 1e-3);
}

#[test]
fn each_failure_puts_back_what_was_there_the_real_device_first() {
    let (v, r) = (fxsound().id, speakers().id);
    // The writes: 0 the virtual device, 1 the real one, then what is put back.
    let cases: [(&[usize], &[usize], &[&String]); 4] = [
        (&[0], &[], &[&v, &v]),
        (&[], &[0], &[&v, &v]),
        (&[1], &[], &[&v, &r, &r, &v]),
        (&[], &[1], &[&v, &r, &r, &v]),
    ];
    for (refused, ignored, writes) in cases {
        let mut desk = Desk::new(100.0, 20.0);
        let before = desk.both();
        desk.mixer().refused = refused.to_vec();
        desk.mixer().ignored = ignored.to_vec();
        desk.click();
        desk.play(1.0, 0.3);
        assert_eq!(desk.outcomes(), [Levelled::Failed]);
        assert_eq!(desk.written().iter().collect::<Vec<_>>(), writes);
        for (before, now) in before.iter().zip(desk.both()) {
            assert!(
                (before.master - now.master).abs() < 0.01,
                "{refused:?} {ignored:?}"
            );
        }
    }
    // The real device went up halfway and cannot be put back: the virtual one stays down.
    let mut real = at(20.0, -65.0, 0.0);
    real.channels[1] -= 3.0;
    let mut desk = Desk::with(at(100.0, -96.0, 0.0), real);
    desk.click();
    desk.mixer().refused = vec![2];
    desk.mixer().half = true;
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [v, r.clone(), r]);
    assert!(desk.level(&fxsound().id).master < -20.0);
}

#[test]
fn a_sum_the_virtual_device_cannot_show_changes_nothing() {
    // The write lands where the slider reads 0 %, or is not made at all.
    for lowest in [-96.0, -30.0] {
        let mut desk = Desk::with(at(5.0, lowest, 0.0), at(2.0, -65.0, 0.0));
        let before = desk.both();
        desk.click();
        desk.play(1.0, 0.3);
        assert_eq!(desk.outcomes(), [Levelled::TooQuiet]);
        for (before, now) in before.iter().zip(desk.both()) {
            assert!((before.master - now.master).abs() < 0.01);
        }
        assert!(!desk.written().contains(&speakers().id));
    }
}

#[test]
fn what_somebody_moves_meanwhile_ends_it() {
    // The virtual device's slider: theirs, and it stays.
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.set(&fxsound().id, at(90.0, -96.0, 0.0));
    desk.h.event(Event::Volume(OUT));
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id]);
    assert_eq!(desk.level(&fxsound().id), at(90.0, -96.0, 0.0));
    // The real device's: the virtual one is put back.
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.set(&speakers().id, at(30.0, -65.0, 0.0));
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
    assert_eq!(desk.level(&speakers().id), at(30.0, -65.0, 0.0));
    assert!(desk.level(&fxsound().id).master.abs() < 0.01);
}

#[test]
fn a_gain_that_cannot_be_read_never_raises_the_real_device_or_the_lane() {
    let mut desk = Desk::new(50.0, 20.0);
    let before = desk.heard();
    desk.mixer().unreadable = true;
    desk.click();
    desk.h.event(Event::Volume(OUT));
    assert!((desk.heard() - before).abs() < 0.01);
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
}

#[test]
fn a_gain_that_comes_down_only_at_the_raise_has_louder_sound_still_to_play() {
    // The lane's gain was not known to be down: nothing goes on, whenever it can be read again.
    let mut desk = Desk::new(100.0, 20.0);
    desk.mixer().unreadable = true;
    desk.click();
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    desk.mixer().unreadable = false;
    desk.play(1.0, 0.3);
    assert!(!desk.written().contains(&speakers().id));
    assert!(desk.level(&fxsound().id).master.abs() < 0.01);
    assert!((desk.kept().expect("kept") - 1.0).abs() < 0.01);
    // Up again in between, and down only as the raise looks.
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    if let Some(stream) = desk.h.engine.lanes.output.stream.as_ref() {
        stream.shared().set_gain(1.0);
    }
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
}

#[test]
fn a_bluetooth_headset_with_a_volume_of_its_own_is_never_levelled() {
    for (bus, own, levelled) in [
        ("BTHENUM", true, false),
        ("BTHENUM", false, true),
        ("HDAUDIO", true, true),
    ] {
        let mut desk = Desk::new(100.0, 20.0);
        let mut headset = headphones();
        headset.enumerator = bus.to_owned();
        desk.h.fake().endpoints = vec![speakers(), headset, fxsound(), microphone()];
        desk.h.event(Event::Devices);
        desk.h.tick(Duration::from_secs(1));
        let mut low = at(30.0, -65.0, 0.0);
        low.own = own;
        desk.set(&headphones().id, low.clone());
        desk.h.send(UiToAudio::SelectDevice {
            node_name: headphones().id,
            direction: OUT,
        });
        desk.play(1.2, 0.0);
        let told = desk.last_told().expect("the headphones");
        assert_eq!((told.quiet.low, told.quiet.by_hand), (true, !levelled));
        assert_eq!(told.quiet.tell, Some(Found::ByTheLane));
        desk.h.send(UiToAudio::LevelOutput(headphones().id));
        desk.play(2.0, 0.3);
        assert_eq!(desk.written().is_empty(), !levelled, "{bus} {own}");
        assert_eq!(desk.level(&headphones().id) == low, !levelled);
    }
}

/// The speakers levelled from 100 % over 20 %, and the lane's device plan then.
fn levelled() -> (Desk, super::super::stream::StreamPlan) {
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Done]);
    let stream = desk.h.engine.lanes.output.stream.as_ref().expect("plays");
    let plan = stream.plan().clone();
    (desk, plan)
}

#[test]
fn the_time_the_system_s_lists_take_does_not_shorten_the_wait() {
    let mut desk = Desk::new(100.0, 20.0);
    let slow = Duration::from_millis(60);
    desk.mixer().slow = slow;
    let now = Instant::now();
    desk.h.engine.level_output(&speakers().id, now);
    let pending = desk
        .h
        .engine
        .levelling
        .as_ref()
        .expect("between its writes");
    // A quarter of a second plays out after the gain is down.
    assert!(pending.due >= now + slow + Duration::from_millis(250));
}

#[test]
fn a_levelled_device_come_back_to_is_no_louder_than_it_was_left() {
    // The slider turned up for the headphones in between, with or without a crash there.
    for crashed in [false, true] {
        let (mut desk, _) = levelled();
        let before = desk.heard();
        desk.select(&headphones());
        assert!(desk.level(&fxsound().id).master < -20.0, "never raised");
        desk.set(&fxsound().id, at(100.0, -96.0, 0.0));
        desk.h.event(Event::Volume(OUT));
        if crashed {
            // All a new process has is the file as it stands now.
            let file = level::render(&desk.h.fake().levels);
            desk.h.engine.levels = level::parse(&file);
            desk.h.engine.lane_gain = super::super::levelling::LaneGain::default();
        }
        desk.select(&speakers());
        let heard = desk.heard();
        assert!((heard - before).abs() < TOLERANCE, "{heard} for {before}");
        // On the same two devices the slider is the user's, over a restart of the stream too.
        desk.set(&fxsound().id, at(60.0, -96.0, 0.0));
        desk.h.event(Event::Volume(OUT));
        desk.start_again();
        assert_eq!(desk.level(&fxsound().id), at(60.0, -96.0, 0.0));
        let before = desk.heard();
        // And that is what it comes back to then.
        desk.select(&headphones());
        desk.set(&fxsound().id, at(100.0, -96.0, 0.0));
        desk.select(&speakers());
        assert!((desk.heard() - before).abs() < TOLERANCE);
    }
}

#[test]
fn another_virtual_device_from_another_real_one_is_lowered_too() {
    let (mut desk, _) = levelled();
    let before = desk.heard();
    desk.select(&headphones());
    let anew = desk.made_anew();
    assert!(
        desk.level(&anew.id).master.abs() < 0.01,
        "the headphones were never levelled"
    );
    desk.select(&speakers());
    let heard = desk.heard();
    assert!((heard - before).abs() < TOLERANCE, "{heard} for {before}");
}

#[test]
fn a_level_refused_or_not_to_be_read_is_tried_again_at_each_start() {
    let (mut desk, _) = levelled();
    let before = desk.heard();
    let next = desk.written().len();
    desk.mixer().refused = (next..next + 100).collect();
    let anew = desk.made_anew();
    for _ in 0..3 {
        assert!((desk.heard() - before).abs() < TOLERANCE, "held");
        assert!(desk.level(&anew.id).master.abs() < 0.01);
        desk.start_again();
    }
    desk.mixer().refused.clear();
    desk.start_again();
    assert!((desk.heard() - before).abs() < TOLERANCE);
    let now = desk.level(&anew.id).master;
    assert!((now - before).abs() < TOLERANCE, "taken at last: {now}");
    assert!(desk.h.engine.levels.levelled.as_ref().is_some_and(|kept| {
        kept.last_was(&anew.id, &speakers().id) && kept.devices.len() == 1
    }));
}

#[test]
fn a_level_not_to_be_read_is_not_taken_from_another_real_device() {
    let (mut desk, _) = levelled();
    let before = desk.heard();
    desk.select(&headphones());
    desk.set(&fxsound().id, at(100.0, -96.0, 0.0));
    desk.h.event(Event::Volume(OUT));
    desk.mixer().unreadable = true;
    desk.select(&speakers());
    assert!((desk.heard() - before).abs() < TOLERANCE);
}

#[test]
fn another_virtual_device_takes_the_level_over_before_it_plays_to_a_levelled_one() {
    let (mut desk, mut plan) = levelled();
    // The user's own slider since, at 10 %: that is the level to carry.
    desk.set(&fxsound().id, at(10.0, -96.0, 0.0));
    desk.h.event(Event::Volume(OUT));
    let before = desk.heard();
    desk.h.engine.remember_lane_level();
    // The cable, or the FxSound device made anew, at 100 %.
    "another".clone_into(&mut plan.capture);
    desk.set("another", at(100.0, -96.0, 0.0));
    desk.h.engine.carry_level(&plan);
    let gain = gain(&desk.level("another"));
    assert!((desk.h.engine.first_gain(&plan, Some(gain)) - gain).abs() < 1e-6);
    let heard = 20.0 * gain.log10() + desk.level(&speakers().id).master;
    assert!((heard - before).abs() < TOLERANCE, "{heard} for {before}");
    // Its own from now on: the user's slider there is not carried away.
    desk.set("another", at(60.0, -96.0, 0.0));
    let writes = desk.written().len();
    desk.h.engine.carry_level(&plan);
    assert_eq!(desk.written().len(), writes);
    // A quieter one is left as it is, and so is one that plays to a device never levelled.
    "quieter".clone_into(&mut plan.capture);
    desk.set("quieter", at(5.0, -96.0, 0.0));
    desk.h.engine.carry_level(&plan);
    (plan.capture, plan.render) = ("another".to_owned(), headphones().id);
    desk.set("another", at(100.0, -96.0, 0.0));
    desk.h.engine.carry_level(&plan);
    assert_eq!(desk.written().len(), writes);
}

#[test]
fn a_virtual_device_that_refuses_the_level_is_not_followed_above_it() {
    let (mut desk, mut plan) = levelled();
    let held = gain(&desk.level(&fxsound().id));
    "another".clone_into(&mut plan.capture);
    desk.set("another", at(100.0, -96.0, 0.0));
    let next = desk.written().len();
    desk.mixer().refused = vec![next];
    desk.h.engine.carry_level(&plan);
    let engine = &mut desk.h.engine;
    assert!((engine.first_gain(&plan, Some(1.0)) - held).abs() < 1e-3);
    // Whatever the slider does above it, and through a mute, until it has been down there.
    for (asked, plays) in [
        (0.8, held),
        (0.0, 0.0),
        (1.0, held),
        (0.01, 0.01),
        (0.8, 0.8),
    ] {
        assert!(
            (engine.lane_gain.read(asked) - plays).abs() < 1e-3,
            "{asked}"
        );
    }
    // While the original FxSound runs nothing is written.
    desk.h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    desk.h.engine.carry_level(&plan);
    assert_eq!(desk.written().len(), next + 1);
    assert!((desk.h.engine.first_gain(&plan, None) - held).abs() < 1e-3);
}

#[test]
fn a_stream_that_starts_with_its_level_unreadable_is_no_louder_than_the_last() {
    let (mut desk, plan) = levelled();
    let before = desk.heard();
    desk.mixer().unreadable = true;
    desk.h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    desk.h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    desk.play(0.4, 0.3);
    assert!((desk.heard() - before).abs() < TOLERANCE);
    // Read again on the beat, without a notification.
    desk.set(&fxsound().id, at(50.0, -96.0, 0.0));
    desk.mixer().unreadable = false;
    desk.play(0.4, 0.3);
    assert!((desk.heard() - at(50.0, -96.0, 0.0).master).abs() < 0.1);
    // After a restart of CrossFX the level kept in the file does.
    let kept = desk.h.fake().levels.levelled.clone().expect("kept");
    assert_eq!(kept.devices.len(), 1);
    let level = kept.level(&speakers().id).expect("kept");
    desk.h.engine.lane_gain = super::super::levelling::LaneGain::default();
    let gain = desk.h.engine.first_gain(&plan, None);
    assert!((20.0 * gain.log10() - level).abs() < 0.1 && level < -20.0);
}

#[test]
fn who_plays_to_the_real_device_must_be_known() {
    let mut desk = Desk::new(100.0, 20.0);
    desk.mixer().untold = true;
    desk.click();
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert!(desk.written().is_empty());
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.mixer().untold = true;
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
}

#[test]
fn a_lane_that_moves_or_stops_meanwhile_undoes_it() {
    let moves = UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    };
    let stops = UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    };
    for message in [moves, stops] {
        let mut desk = Desk::new(100.0, 20.0);
        desk.click();
        desk.h.send(message);
        assert_eq!(desk.outcomes(), [Levelled::Failed]);
        desk.play(2.0, 0.3);
        assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
        let [virtual_device, real] = desk.both();
        assert!(virtual_device.master.abs() < 0.01);
        assert_eq!(real, at(20.0, -65.0, 0.0));
        assert!((desk.kept().expect("kept") - 1.0).abs() < 0.01);
    }
    // A click that comes after the lane has moved on is for a device it does not play to.
    let mut desk = Desk::new(100.0, 20.0);
    desk.h.send(UiToAudio::LevelOutput(headphones().id));
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert!(desk.written().is_empty());
}

#[test]
fn nothing_is_written_while_the_original_runs() {
    let original = || Some("FxSound.exe (process 12364)".to_owned());
    let mut desk = Desk::new(100.0, 20.0);
    desk.h.fake().original = original();
    desk.click();
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert!(desk.written().is_empty());
    // Started between the two writes: the level stays where it is, and the one kept before it.
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.h.fake().original = original();
    desk.play(3.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert_eq!(desk.written(), [fxsound().id]);
    assert!((desk.kept().expect("kept") - 1.0).abs() < 0.01);
}

#[test]
fn another_program_on_the_real_device_is_never_made_louder() {
    let mut desk = Desk::new(100.0, 20.0);
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.click();
    assert_eq!(desk.outcomes(), [Levelled::InUse]);
    assert!(desk.written().is_empty());
    let mut desk = Desk::new(100.0, 20.0);
    desk.click();
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::InUse]);
    assert_eq!(desk.written(), [fxsound().id, fxsound().id]);
}

#[test]
fn a_low_device_is_told_of_and_every_one_the_lane_changes_to() {
    let mut desk = Desk::new(100.0, 20.0);
    let first = desk.last_told().expect("the speakers");
    assert!(first.quiet.low && first.quiet.tell.is_none());
    desk.play(4.0, 0.3);
    let told = desk.last_told().expect("the speakers");
    assert_eq!(told.quiet.tell, Some(Found::ByTheLane));
    assert_eq!(told.levels.map(|levels| levels.percent), Some(20));
    desk.h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    desk.play(1.2, 0.0);
    let told = desk.last_told().expect("the headphones");
    assert_eq!(told.device, headphones().id);
    assert_eq!(told.quiet.tell, Some(Found::ByTheLane));
    assert!(desk.written().is_empty(), "only a click writes");
    // Levelled: no longer low, and forgotten once the lane has settled.
    desk.h.send(UiToAudio::LevelOutput(headphones().id));
    desk.play(6.0, 0.3);
    let told = desk.last_told().expect("the headphones");
    assert!(!told.quiet.low && told.quiet.enough && told.quiet.tell.is_none());
}
