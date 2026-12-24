//! "Level" and the low real device against the fake system: a mixer of numbers in memory. Nothing
//! here reads or writes a volume of the machine.

use crossfx_core::quiet_output::{Found, Levelled};

use super::super::levelling::{EndpointLevel, LevelWrite, STRAIGHT_LOOK, TOLERANCE, plan};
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
    /// CrossFX's record cannot be written.
    pub(super) full_disk: bool,
    /// How long telling it takes.
    pub(super) slow: Duration,
    /// The output lane's last stream, by its real device.
    pub(super) lane: Option<(String, std::sync::Weak<stream::StreamShared>)>,
    /// Where music plays: Windows' default.
    default: String,
    /// The loudest a 0 dBFS music was heard since it was last asked for.
    loudest: f32,
    /// The volumes and CrossFX's record at every step: what a crash there leaves.
    moments: Vec<(HashMap<String, EndpointLevel>, level::Levels)>,
}

impl Mixer {
    /// How loud a 0 dBFS music is heard now, in decibels.
    fn music(&self) -> f32 {
        if let Some(direct) = self.devices.get(&self.default)
            && self.default != fxsound().id
        {
            return direct.master;
        }
        let lane = self.lane.as_ref();
        lane.and_then(|(real, lane)| {
            let gain = lane.upgrade()?.gain();
            Some(20.0 * gain.log10() + self.devices.get(real)?.master)
        })
        .unwrap_or(f32::NEG_INFINITY)
    }

    fn listen(&mut self) {
        self.loudest = self.loudest.max(self.music());
    }

    pub(super) fn default_is(&mut self, id: &str) {
        self.listen();
        id.clone_into(&mut self.default);
        self.listen();
    }

    pub(super) fn moment(&mut self, levels: &level::Levels) {
        self.listen();
        self.moments.push((self.devices.clone(), levels.clone()));
    }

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
            mixer.default = speakers().id;
            mixer.loudest = f32::NEG_INFINITY;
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
            self.mixer().listen();
            self.h.tick(BEAT);
            self.mixer().listen();
        }
    }

    /// How loud music is heard, through the lane or without it.
    fn music(&self) -> f32 {
        self.mixer().music()
    }

    /// The loudest it was heard since this was last asked.
    fn loudest(&self) -> f32 {
        std::mem::replace(&mut self.mixer().loudest, f32::NEG_INFINITY)
    }

    /// Windows' slider, moved by the user.
    fn slide(&mut self, percent: f32) {
        self.set(&fxsound().id, at(percent, -96.0, 0.0));
        self.h.event(Event::Volume(OUT));
    }

    /// The real device's own slider, moved by the user.
    fn move_real(&mut self, percent: f32) {
        self.set(&speakers().id, at(percent, -65.0, 0.0));
        self.h.event(Event::RealVolume);
    }

    /// The user, another program or Windows gives the playback defaults to `device`, as Windows
    /// tells it.
    fn pick_in_windows(&mut self, device: &Endpoint) {
        self.mixer().default.clone_from(&device.id);
        let roles = [Role::Console, Role::Multimedia];
        for role in roles {
            let defaults = &mut self.h.fake().defaults.output;
            defaults.set(role, Some(device.id.clone()));
        }
        for role in roles {
            let changed = Event::DefaultChanged {
                direction: OUT,
                role,
                id: Some(device.id.clone()),
            };
            let now = self.h.now;
            self.h.engine.event(changed, now);
        }
    }

    /// The running stream's device, real or virtual, goes: `left` are the endpoints still there.
    fn goes(&mut self, left: Vec<Endpoint>) {
        self.h.fake().endpoints = left;
        let (ended, outcome) = self.h.fake().ended.output.clone().expect("plays");
        *outcome.lock().expect("the outcome") = Outcome::DeviceGone;
        ended.store(true, Ordering::Relaxed);
        self.h.event(Event::Devices);
    }

    /// The speakers are pulled out, `left` being the endpoints there are then, and come back at
    /// `percent` after `seconds`.
    fn replug(&mut self, left: Vec<Endpoint>, seconds: f32, percent: f32) {
        self.mixer().devices.remove(&speakers().id);
        self.goes(left);
        self.play(seconds, 0.3);
        self.set(&speakers().id, at(percent, -65.0, 0.0));
        self.h.fake().endpoints = vec![speakers(), headphones(), fxsound(), microphone()];
        self.h.event(Event::Devices);
    }

    fn power(&mut self, want: bool) {
        self.h.send(UiToAudio::SetAsDefault {
            direction: OUT,
            want,
        });
    }

    /// The next run of CrossFX on this machine, not started yet: all it has is what Windows and the
    /// files keep.
    fn next(&mut self, options: &StartOptions) -> Self {
        let file = level::parse(&level::render(&self.h.fake().levels));
        let mut h = harness_after(&mut self.h, options);
        h.fake().gain = None;
        h.fake().mixer = Arc::clone(&self.mixer);
        h.fake().levels = file.clone();
        h.engine.levels = file;
        Self {
            h,
            mixer: Arc::clone(&self.mixer),
        }
    }

    /// This run starts with the lane on `device`, which plays there for `seconds`, and goes on from
    /// there. Where the slider stood for it.
    fn pass_by(&mut self, device: &Endpoint, seconds: f32) -> f32 {
        let there = self.h.fake().endpoints.clone();
        let real = |endpoint: &Endpoint| endpoint.virtual_kind().is_none();
        self.h.fake().endpoints = there
            .iter()
            .filter(|endpoint| {
                endpoint.direction != OUT || !real(endpoint) || endpoint.id == device.id
            })
            .cloned()
            .collect();
        self.h.start();
        let stream = self.h.engine.lanes.output.stream.as_ref().expect("plays");
        assert_eq!(stream.plan().render, device.id);
        self.play(seconds, 0.3);
        let slider = self.level(&fxsound().id).master;
        self.h.fake().endpoints = there;
        self.h.event(Event::Devices);
        slider
    }

    fn quit(&mut self) {
        self.h.engine.shutdown();
        self.mixer().listen();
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
    assert_eq!(desk.both(), both, "left and come back to");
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
    desk.loudest();
    desk.mixer().moments.clear();
    (desk, plan)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.2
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

/// A way of leaving the speakers: its name, and what happens.
type Leave = (&'static str, fn(&mut Desk));

fn ways_to_leave() -> Vec<Leave> {
    vec![
        ("quit", Desk::quit),
        ("the power off", |desk| desk.power(false)),
        ("the output off", |desk| {
            desk.h.send(UiToAudio::DetachLane(OUT));
        }),
        ("another device", |desk| {
            desk.h.send(UiToAudio::SelectDevice {
                node_name: headphones().id,
                direction: OUT,
            });
        }),
        ("a stream stuck on its way to another device", |desk| {
            // Its thread stays in WASAPI past the stop's wait (review C, d2-1).
            let (stays, stuck) = crossbeam_channel::bounded::<()>(0);
            std::mem::forget(stays);
            if let Ok(mut slot) = desk.h.fake().stuck.lock() {
                *slot = Some(stuck);
            }
            desk.h.send(UiToAudio::SelectDevice {
                node_name: headphones().id,
                direction: OUT,
            });
        }),
        ("a stream stuck as it restarts", |desk| {
            let (stays, stuck) = crossbeam_channel::bounded::<()>(0);
            std::mem::forget(stays);
            if let Ok(mut slot) = desk.h.fake().stuck.lock() {
                *slot = Some(stuck);
            }
            desk.h.send(UiToAudio::Restart);
        }),
        ("another session", |desk| {
            desk.h.fake().console = false;
            desk.h.event(Event::Console);
        }),
        ("the original", |desk| {
            desk.h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
            desk.h.event(Event::Session(fxsound().id));
        }),
        ("exclusive use", |desk| {
            let (ended, outcome) = desk.h.fake().ended.output.clone().expect("plays");
            *outcome.lock().expect("the outcome") =
                Outcome::Failed(AudioError::VirtualDeviceInExclusiveUse);
            ended.store(true, Ordering::Relaxed);
            desk.h.tick(BEAT);
        }),
    ]
}

#[test]
fn every_way_of_leaving_lowers_the_device_to_what_was_heard_first() {
    for (way, leave) in ways_to_leave() {
        for percent in [None, Some(60.0), Some(8.0)] {
            let (mut desk, _) = levelled();
            if let Some(percent) = percent {
                desk.slide(percent);
                desk.play(1.2, 0.3);
            }
            let before = desk.music();
            desk.loudest();
            let writes = desk.written().len();
            leave(&mut desk);
            let real = desk.level(&speakers().id).master;
            assert!(near(real, before), "{way}: {real} for {before}");
            assert_eq!(desk.written()[writes..], [speakers().id], "{way}");
            if way == "another device" {
                continue;
            }
            if way == "a stream stuck on its way to another device" {
                // Straight on the device picked, at its own level, as the lane would have played.
                let heard = desk.music();
                let picked = desk.level(&headphones().id).master;
                assert!(near(heard, picked), "{way}: {heard} for {picked}");
                continue;
            }
            assert!(desk.loudest() <= before + TOLERANCE, "{way}");
            if way != "the original" {
                assert!(near(desk.music(), before), "{way}: heard straight there");
            }
        }
    }
}

#[test]
fn a_pause_a_restart_of_the_stream_and_a_mute_are_no_leaving() {
    let (mut desk, _) = levelled();
    let writes = desk.written().len();
    desk.play(30.0, 0.0);
    desk.h.send(UiToAudio::Restart);
    desk.play(1.0, 0.3);
    desk.h.send(UiToAudio::SystemSleeping(true));
    desk.h.send(UiToAudio::SystemSleeping(false));
    desk.play(3.0, 0.3);
    // The slider moved between two streams is the user's.
    desk.slide(50.0);
    desk.h.send(UiToAudio::Restart);
    desk.play(1.0, 0.3);
    assert_eq!(desk.written().len(), writes);
    assert!(near(desk.heard(), at(50.0, -96.0, 0.0).master));
    // Left while muted: the level under the mute, and no mute is written.
    let muted = EndpointLevel {
        muted: true,
        ..at(50.0, -96.0, 0.0)
    };
    desk.set(&fxsound().id, muted);
    desk.h.event(Event::Volume(OUT));
    desk.quit();
    let real = desk.level(&speakers().id);
    assert!(near(real.master, at(50.0, -96.0, 0.0).master) && !real.muted);
}

#[test]
fn a_device_that_refuses_to_be_lowered_does_not_keep_the_default() {
    for ignored in [false, true] {
        let (mut desk, _) = levelled();
        let next = desk.written().len();
        if ignored {
            desk.mixer().ignored = vec![next];
        } else {
            desk.mixer().refused = vec![next];
        }
        desk.quit();
        assert_eq!(desk.h.defaults(OUT), all_roles(&speakers().id));
        assert_eq!(desk.level(&speakers().id).master, 0.0);
        // The next start knows it is up, and not by the user's will.
        let mut desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.play(1.0, 0.3);
        assert!(near(desk.music(), -23.97), "{}", desk.music());
    }
}

#[test]
fn quit_and_start_ten_times_changes_nothing() {
    for (percent, peak) in [
        (20.0, 0.3),
        (20.0, 0.0),
        (63.0, 0.0),
        (4.0, 0.3),
        (0.0, 0.0),
    ] {
        let (mut desk, _) = levelled();
        desk.slide(percent);
        let before = desk.music();
        desk.loudest();
        for _ in 0..10 {
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.h.start();
            desk.play(2.0, peak);
            let slider = desk.level(&fxsound().id).scalar * 100.0;
            assert!((slider - percent).abs() < 0.5, "{slider} for {percent}");
            let real = desk.level(&speakers().id).master;
            assert_eq!(real == 0.0, peak == 0.0, "{percent}: up in silence, {real}");
        }
        if percent > 0.0 {
            assert!(near(desk.music(), before));
            let loudest = desk.loudest();
            assert!(loudest <= before + TOLERANCE, "{loudest} for {before}");
        } else {
            assert!(desk.music() < -90.0);
        }
    }
}

#[test]
fn what_the_user_set_in_windows_meanwhile_counts() {
    for (percent, peak) in [
        (40.0, 0.3),
        (40.0, 0.0),
        (5.0, 0.3),
        (100.0, 0.3),
        (0.0, 0.3),
    ] {
        let (mut desk, _) = levelled();
        desk.quit();
        desk.set(&speakers().id, at(percent, -65.0, 0.0));
        let will = desk.level(&speakers().id).master;
        desk.loudest();
        let mut desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.play(2.0, peak);
        let slider = desk.level(&fxsound().id).scalar * 100.0;
        assert!((slider - percent).abs() < 0.5, "{slider} for {percent}");
        if percent > 0.0 {
            assert!(near(desk.music(), will), "{percent}");
        }
        assert!(desk.loudest() <= will + TOLERANCE, "{percent}");
    }
}

#[test]
fn a_crash_at_any_step_is_never_louder() {
    // Every step of a quit, a start with music and one without, a change of device and back, and a
    // "Stop": the machine and the files as they stood there.
    let (mut desk, _) = levelled();
    let before = desk.music();
    desk.quit();
    for peak in [0.3, 0.0] {
        desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.play(2.0, peak);
        desk.select(&headphones());
        desk.select(&speakers());
        desk.quit();
    }
    desk = desk.next(&StartOptions::default());
    desk.h.start();
    desk.play(2.0, 0.0);
    desk.h.send(UiToAudio::StopLevelling(speakers().id));
    let mut moments = std::mem::take(&mut desk.mixer().moments);
    // And the click itself.
    let mut click = Desk::new(100.0, 20.0);
    click.click();
    click.play(1.0, 0.3);
    moments.append(&mut click.mixer().moments);
    assert!(moments.len() > 30, "{}", moments.len());
    for (devices, levels) in moments {
        for guarded in [true, false] {
            let mut h = harness_recorded(
                vec![speakers(), headphones(), fxsound(), microphone()],
                all_roles(&fxsound().id),
                all_roles(&microphone().id),
                &StartOptions {
                    output_enabled: !guarded,
                    want_default: !guarded,
                    ..StartOptions::default()
                },
                PerDirection {
                    output: Some(fxsound().id),
                    input: None,
                },
            );
            h.fake().gain = None;
            h.fake().levels = levels.clone();
            h.engine.levels = level::parse(&level::render(&levels));
            let mixer = Arc::clone(&h.fake().mixer);
            {
                let mut mixer = mixer.lock().expect("the mixer");
                mixer.devices.clone_from(&devices);
                mixer.default = fxsound().id;
                mixer.loudest = f32::NEG_INFINITY;
            }
            let mut after = Desk { h, mixer };
            if guarded {
                let remembered = PerDirection {
                    output: speakers().id,
                    input: String::new(),
                };
                let now = after.h.now;
                after.h.engine.repair_once(now, remembered);
                assert_eq!(after.h.defaults(OUT), all_roles(&speakers().id));
            } else {
                after.h.start();
                after.h.send(UiToAudio::SelectDevice {
                    node_name: speakers().id,
                    direction: OUT,
                });
                after.play(2.0, 0.3);
            }
            let (heard, loudest) = (after.music(), after.loudest());
            let virtual_device = devices[&fxsound().id].master;
            assert!(
                heard.max(loudest) <= before + TOLERANCE,
                "{guarded}: {heard}, {loudest} for {before}, {virtual_device}, {levels:?}"
            );
        }
    }
}

#[test]
fn the_record_follows_the_slider_once_a_second() {
    let (mut desk, _) = levelled();
    let kept = desk.h.fake().levels_kept;
    for step in 0..25_u8 {
        desk.slide(20.0 - f32::from(step) * 0.6);
        desk.play(0.2, 0.3);
    }
    let kept = desk.h.fake().levels_kept - kept;
    assert!((4..=6).contains(&kept), "{kept} in five seconds");
    desk.play(1.2, 0.3);
    let before = desk.music();
    // Killed: the guard lowers the device by the record, then gives the default back.
    desk.loudest();
    let options = StartOptions {
        output_enabled: false,
        want_default: false,
        ..StartOptions::default()
    };
    let mut guard = desk.next(&options);
    let now = guard.h.now;
    let remembered = PerDirection {
        output: speakers().id,
        input: String::new(),
    };
    guard.h.engine.repair_once(now, remembered);
    assert_eq!(guard.h.defaults(OUT), all_roles(&speakers().id));
    assert!(near(guard.music(), before));
    assert!(guard.loudest() <= before + TOLERANCE);
    // One somebody moved since is theirs.
    let (mut desk, _) = levelled();
    let mut guard = desk.next(&options);
    guard.set(&speakers().id, at(70.0, -65.0, 0.0));
    let writes = guard.written().len();
    guard.h.engine.repair_once(now, PerDirection::default());
    assert_eq!(guard.written().len(), writes);
}

#[test]
fn two_levelled_devices_each_keep_their_loudness() {
    let (mut desk, _) = levelled();
    desk.select(&headphones());
    assert!(desk.level(&fxsound().id).master < -20.0, "never raised");
    desk.slide(100.0);
    desk.h.send(UiToAudio::LevelOutput(headphones().id));
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Done]);
    let (speaker, headphone) = (-23.97, at(30.0, -65.0, 0.0).master);
    for _ in 0..5 {
        for (device, other, loud) in [
            (speakers(), headphones(), speaker),
            (headphones(), speakers(), headphone),
        ] {
            desk.select(&device);
            assert!(near(desk.music(), loud), "{} for {loud}", desk.music());
            assert_eq!(desk.level(&device.id).master, 0.0);
            let down = if device == speakers() {
                headphone
            } else {
                speaker
            };
            assert!(near(desk.level(&other.id).master, down));
        }
    }
}

#[test]
fn a_device_unplugged_while_it_played_is_lowered_as_it_comes_back() {
    let (mut desk, _) = levelled();
    desk.slide(30.0);
    let before = desk.music();
    desk.h.fake().endpoints = vec![headphones(), fxsound(), microphone()];
    let (ended, outcome) = desk.h.fake().ended.output.clone().expect("plays");
    *outcome.lock().expect("the outcome") = Outcome::DeviceGone;
    ended.store(true, Ordering::Relaxed);
    desk.h.event(Event::Devices);
    desk.play(5.0, 0.3);
    assert_eq!(desk.level(&speakers().id).master, 0.0, "not there to lower");
    desk.power(false);
    desk.h.fake().endpoints = vec![speakers(), headphones(), fxsound(), microphone()];
    desk.h.event(Event::Devices);
    assert!(near(desk.level(&speakers().id).master, before));
}

#[test]
fn while_somebody_plays_straight_to_the_device_it_stays_down_and_the_slider_still_works() {
    let (mut desk, _) = levelled();
    desk.quit();
    let mut desk = desk.next(&StartOptions::default());
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.h.start();
    desk.play(3.0, 0.0);
    let straight = desk.level(&speakers().id).master;
    assert!(near(straight, -23.97), "not louder: {straight}");
    assert!(near(desk.heard(), -23.97));
    let told = desk.last_told().expect("the speakers");
    assert!(told.quiet.kept && !told.quiet.low, "{told:?}");
    // Down with the slider: the lane. Up beyond what it can make up for: the device goes along.
    for percent in [10.0, 15.0, 45.0, 30.0] {
        desk.slide(percent);
        assert!(near(desk.heard(), at(percent, -96.0, 0.0).master));
    }
    assert!(near(
        desk.level(&speakers().id).master,
        at(45.0, -65.0, 0.0).master
    ));
    // The device's own slider takes Windows' one along, with the lane's part kept.
    let lane = desk.heard() - desk.level(&speakers().id).master;
    desk.move_real(25.0);
    let heard = at(25.0, -65.0, 0.0).master + lane;
    assert!(near(desk.heard(), heard));
    assert!(near(desk.level(&fxsound().id).master, heard));
    // Alone with a silence: up, and as loud as it was.
    desk.h.fake().playing.clear();
    desk.play(2.0, 0.3);
    assert!(
        desk.level(&speakers().id).master < -10.0,
        "not in the music"
    );
    desk.loudest();
    desk.play(5.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
}

/// Review C, au5-1b: a call program follows Windows' communications default, which the lane leaves
/// on the real device. One that starts while the levelled device is up has it lowered within a
/// beat, the lane making up; it stays down through the call and a session that flaps, and goes up
/// again only in a silence after the call and the hold. Nothing is ever louder.
#[test]
fn a_call_straight_to_the_raised_device_has_it_lowered_within_a_beat() {
    let (mut desk, _) = levelled();
    let heard = desk.heard();
    // The communications default on the device, and nobody playing there: nothing changes.
    desk.h
        .fake()
        .defaults
        .output
        .set(Role::Communications, Some(speakers().id));
    desk.play(5.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    desk.play(2.0, 0.3);
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    desk.loudest();
    // The call starts while music plays.
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.play(0.2, 0.3);
    assert!(near(desk.level(&speakers().id).master, -23.97), "one beat");
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
    // Through the call, silences and all, it stays down.
    desk.play(60.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(near(desk.heard(), heard));
    // The call ends: up in a silence, as loud as before.
    desk.h.fake().playing.clear();
    desk.play(5.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
    // A session that flaps: down at once, and not up again within the hold however often it stops.
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.play(0.2, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    for _ in 0..5 {
        desk.h.fake().playing.clear();
        desk.play(4.0, 0.0);
        assert!(near(desk.level(&speakers().id).master, -23.97), "held");
        desk.h.fake().playing.insert(speakers().id, vec![77]);
        desk.play(1.0, 0.0);
        assert!(near(desk.level(&speakers().id).master, -23.97));
    }
    desk.h.fake().playing.clear();
    desk.play(10.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0, "after the hold");
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
}

/// Killed while a call had the levelled device down: the next start finds it down, keeps it there
/// while the call goes on, and raises it in a silence after; "Level" clicked during a call does
/// nothing.
#[test]
fn a_call_outlives_a_kill_and_a_click_during_it_does_nothing() {
    let (mut desk, _) = levelled();
    let heard = desk.heard();
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.play(1.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    // Killed: no shutdown.
    let mut desk = desk.next(&StartOptions::default());
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.h.start();
    desk.play(10.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(near(desk.heard(), heard));
    desk.h.fake().playing.clear();
    desk.play(5.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    assert!(near(desk.heard(), heard));
    // A click while a call plays there.
    let mut desk = Desk::new(100.0, 20.0);
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.click();
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::InUse]);
    assert!(desk.written().is_empty());
}

/// Review C, au5-1c: while the levelled device stands raised, the loop also looks every
/// [`STRAIGHT_LOOK`] between two beats, and only for that: a call that starts between two beats is
/// lowered at the next look, the lane making up. Nothing looks between beats without a raised
/// levelled device.
#[test]
fn a_call_that_starts_between_two_beats_is_lowered_at_the_next_look() {
    let mut h = harness();
    h.start();
    assert!(
        !h.engine.looks_straight(),
        "nothing levelled: no look between beats"
    );
    let mut desk = Desk::new(100.0, 20.0);
    desk.play(2.0, 0.3);
    assert!(!desk.h.engine.looks_straight(), "not levelled yet");
    let (mut desk, _) = levelled();
    let heard = desk.heard();
    assert!(
        desk.h.engine.looks_straight(),
        "raised: looked at between beats"
    );
    desk.play(2.0, 0.3);
    desk.loudest();
    // The call starts just after a beat: the next look, not the next beat, has the device down.
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.h.now += STRAIGHT_LOOK;
    desk.h.engine.look_straight(desk.h.now);
    desk.h.engine.settle(desk.h.now);
    desk.mixer().listen();
    assert!(
        near(desk.level(&speakers().id).master, -23.97),
        "within a look"
    );
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
    assert!(
        !desk.h.engine.looks_straight(),
        "down: no look between beats"
    );
    // Held through the call and the hold, as when a beat saw it.
    desk.play(20.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    desk.h.fake().playing.clear();
    desk.play(15.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0, "up after the hold");
    assert!(near(desk.heard(), heard));
    assert!(
        desk.h.engine.looks_straight(),
        "raised again: looked at again"
    );
}

/// Review C, au5-1c: the raised levelled device's sessions are watched, and one another program
/// opens there has it lowered at once, before that session plays. One opened that never plays keeps
/// it down only for the hold; the watch goes with the device's being raised, and with its levelling.
#[test]
fn a_session_opened_on_the_raised_device_has_it_lowered_before_it_plays() {
    let (mut desk, _) = levelled();
    let heard = desk.heard();
    assert!(
        desk.h.fake().watched.contains(&speakers().id),
        "watched while raised"
    );
    desk.play(2.0, 0.3);
    desk.loudest();
    // A session opened there, nothing played yet.
    desk.h.event(Event::Session(speakers().id));
    desk.mixer().listen();
    assert!(
        near(desk.level(&speakers().id).master, -23.97),
        "down before it plays"
    );
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
    assert!(
        !desk.h.fake().watched.contains(&speakers().id),
        "down: not watched"
    );
    // It never plays: down through the hold, up in a silence after it.
    desk.play(20.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97), "held");
    desk.play(15.0, 0.0);
    assert_eq!(desk.level(&speakers().id).master, 0.0, "up after the hold");
    assert!(near(desk.heard(), heard));
    assert!(desk.loudest() <= heard + TOLERANCE);
    assert!(
        desk.h.fake().watched.contains(&speakers().id),
        "raised: watched again"
    );
    // A session on another endpoint changes nothing.
    desk.h.event(Event::Session(headphones().id));
    assert_eq!(desk.level(&speakers().id).master, 0.0);
    // Its levelling stopped: no longer watched, nor looked at between beats.
    desk.h.send(UiToAudio::StopLevelling(speakers().id));
    desk.play(1.0, 0.3);
    assert!(
        !desk.h.fake().watched.contains(&speakers().id),
        "left: not watched"
    );
    assert!(!desk.h.engine.looks_straight());
}

/// Review C, e02-1: the lane comes back to a levelled device that stands at 100 % already — turned
/// up by hand while the lane played elsewhere, or brought back so by its driver after a call had
/// it down — and so up without CrossFX raising it: it is watched as one CrossFX raised, and another
/// program that opens a session there, or plays there between two beats, has it lowered at once.
#[test]
fn a_device_back_at_its_full_level_is_watched_as_a_raised_one() {
    for (by_hand, opened) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut desk, _) = levelled();
        let heard = desk.heard();
        if by_hand {
            desk.select(&headphones());
            desk.set(&speakers().id, at(100.0, -65.0, 0.0));
            desk.select(&speakers());
        } else {
            desk.h.fake().playing.insert(speakers().id, vec![77]);
            desk.play(0.2, 0.3);
            assert!(near(desk.level(&speakers().id).master, -23.97), "the call");
            desk.h.fake().playing.clear();
            desk.replug(vec![fxsound(), microphone()], 0.4, 100.0);
        }
        let case = (by_hand, opened);
        desk.play(2.0, 0.3);
        assert_eq!(desk.level(&speakers().id).master, 0.0, "back at 100 %");
        assert!(near(desk.heard(), heard), "{case:?}: {}", desk.heard());
        assert!(desk.h.engine.looks_straight(), "{case:?}: looked at");
        assert!(
            desk.h.fake().watched.contains(&speakers().id),
            "{case:?}: watched"
        );
        desk.loudest();
        if opened {
            desk.h.event(Event::Session(speakers().id));
        } else {
            desk.h.fake().playing.insert(speakers().id, vec![77]);
            desk.h.now += STRAIGHT_LOOK;
            desk.h.engine.look_straight(desk.h.now);
            desk.h.engine.settle(desk.h.now);
        }
        desk.mixer().listen();
        assert!(
            near(desk.level(&speakers().id).master, -23.97),
            "{case:?}: down within a look"
        );
        assert!(near(desk.heard(), heard));
        assert!(desk.loudest() <= heard + TOLERANCE);
    }
}

#[test]
fn a_silence_that_ends_too_soon_or_a_gain_not_read_raises_nothing() {
    let (mut desk, _) = levelled();
    desk.quit();
    let mut desk = desk.next(&StartOptions::default());
    desk.h.start();
    desk.mixer().unreadable = true;
    desk.play(5.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(near(desk.heard(), -23.97));
    desk.mixer().unreadable = false;
    // Somebody comes to play there between the lane's gain and the device.
    let mut waited = 0;
    while near(desk.heard(), -23.97) {
        desk.play(0.2, 0.0);
        waited += 1;
        assert!(waited < 50);
    }
    desk.h.fake().playing.insert(speakers().id, vec![77]);
    desk.play(1.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(near(desk.heard(), -23.97));
    // Left between the two: the level meant, not the dip.
    desk.h.fake().playing.clear();
    while near(desk.heard(), -23.97) {
        desk.play(0.2, 0.0);
    }
    desk.quit();
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(desk.loudest() <= -23.0);
}

#[test]
fn stop_gives_the_device_what_is_heard_and_the_slider_100_percent() {
    for (percent, again) in [(20.0, false), (55.0, false), (55.0, true)] {
        let (mut desk, _) = levelled();
        desk.slide(percent);
        if again {
            // With music from the start: the lane makes up.
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.h.start();
            desk.play(1.0, 0.3);
        }
        let before = desk.music();
        desk.loudest();
        let writes = desk.written().len();
        desk.h.send(UiToAudio::StopLevelling(speakers().id));
        assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
        if !again {
            assert_eq!(desk.written()[writes..], [speakers().id, fxsound().id]);
        }
        assert!(near(desk.music(), before));
        assert!(near(desk.level(&speakers().id).master, before));
        assert!(desk.level(&fxsound().id).master.abs() < 0.01);
        assert!((desk.kept().expect("kept") - 1.0).abs() < 0.01);
        assert!(desk.h.fake().levels.levelled.is_none());
        let writes = desk.written().len();
        desk.play(5.0, 0.0);
        desk.slide(50.0);
        desk.quit();
        assert_eq!(desk.written().len(), writes, "never written again");
        assert!(desk.loudest() <= before + TOLERANCE);
    }
    // Either device refuses: as loud as it was, and still levelled.
    for refused in 0..2 {
        let (mut desk, _) = levelled();
        let next = desk.written().len();
        desk.mixer().refused = vec![next + refused];
        desk.h.send(UiToAudio::StopLevelling(speakers().id));
        assert_eq!(desk.outcomes(), [Levelled::NotStopped]);
        assert!(near(desk.music(), -23.97), "{}", desk.music());
        assert!(desk.loudest() <= -23.0);
        assert!(desk.h.fake().levels.levelled.is_some());
    }
}

#[test]
fn the_original_s_mirror_is_not_followed() {
    // It writes the real device's full level onto its own as it starts.
    let (mut desk, _) = levelled();
    let before = desk.music();
    desk.h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    desk.slide(100.0);
    assert!(desk.h.engine.lanes.output.stream.is_none(), "stands aside");
    assert!(near(desk.level(&speakers().id).master, before));
    // It wrote the real device: that is its own.
    let (mut desk, _) = levelled();
    desk.h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    desk.set(&speakers().id, at(35.0, -65.0, 0.0));
    let writes = desk.written().len();
    desk.h.event(Event::Session(fxsound().id));
    assert!(desk.h.engine.lanes.output.stream.is_none(), "stands aside");
    assert_eq!(desk.written().len(), writes);
}

#[test]
fn the_balance_survives_a_slider_at_0() {
    let mut left = at(20.0, -65.0, 0.0);
    left.channels[1] -= 7.5;
    let mut desk = Desk::with(at(100.0, -96.0, 0.0), left);
    desk.click();
    desk.play(1.0, 0.3);
    for percent in [0.0, 1.5, 40.0] {
        desk.slide(percent);
        desk.quit();
        desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.play(2.0, 0.0);
        let real = desk.level(&speakers().id);
        assert!(near(real.channels[0], 0.0) && near(real.channels[1], -7.5));
    }
}

#[test]
fn another_virtual_device_takes_the_level_or_the_real_one_stays_down() {
    for (refused, unreadable) in [(0, false), (1, false), (0, true)] {
        let (mut desk, _) = levelled();
        desk.slide(10.0);
        let before = desk.music();
        if refused > 0 {
            // The new device refuses, the real one was lowered before.
            let next = desk.written().len() + 1;
            desk.mixer().refused = (next..next + 50).collect();
        }
        desk.mixer().unreadable = unreadable;
        let anew = desk.made_anew();
        assert!(desk.heard() <= before + TOLERANCE, "{}", desk.heard());
        assert!(near(desk.heard(), before), "{refused} {unreadable}");
        assert_eq!(desk.level(&anew.id).master.abs() < 0.01, refused > 0);
        desk.mixer().refused.clear();
        desk.mixer().unreadable = false;
        desk.start_again();
        assert!(near(desk.heard(), before));
        assert!(near(desk.level(&anew.id).master, before), "taken at last");
    }
}

#[test]
fn a_lane_whose_devices_both_refuse_is_not_followed_above_the_level() {
    let (mut desk, mut plan) = levelled();
    let held = gain(&desk.level(&fxsound().id));
    "another".clone_into(&mut plan.capture);
    desk.set("another", at(100.0, -96.0, 0.0));
    let next = desk.written().len();
    desk.mixer().refused = (next..next + 50).collect();
    desk.h.engine.come_to(&plan);
    let engine = &mut desk.h.engine;
    assert!((engine.first_gain(&plan, Some(1.0)) - held).abs() < 1e-3);
    assert!((engine.first_gain(&plan, None) - held).abs() < 1e-3);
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
}

#[test]
fn a_stream_that_starts_with_its_level_unreadable_is_no_louder_than_the_last() {
    let (mut desk, plan) = levelled();
    let before = desk.heard();
    desk.mixer().unreadable = true;
    desk.start_again();
    assert!(near(desk.heard(), before));
    // Read again on the beat, without a notification.
    desk.set(&fxsound().id, at(50.0, -96.0, 0.0));
    desk.mixer().unreadable = false;
    desk.play(0.4, 0.3);
    assert!(near(desk.heard(), at(50.0, -96.0, 0.0).master));
    // What was played to the levelled device says nothing above the slider for another one.
    desk.slide(20.0);
    desk.mixer().unreadable = true;
    desk.select(&headphones());
    let stream = desk.h.engine.lanes.output.stream.as_ref().expect("plays");
    assert!(stream.shared().gain() < 0.1);
    // After a restart of CrossFX the level kept in the file does.
    desk.h.engine.lane_gain = super::super::levelling::LaneGain::default();
    let gain = desk.h.engine.first_gain(&plan, None);
    assert!(near(20.0 * gain.log10(), before), "{gain}");
}

#[test]
fn a_device_never_levelled_is_never_written() {
    // As with a 1.1.1 state file, which names none.
    let mut desk = Desk::new(60.0, 20.0);
    let file = "[fxsound-other]\nscalar = 0.6\nname = \"FxSound Speakers\"\n";
    desk.h.engine.levels = level::parse(file);
    assert!(desk.h.engine.levels.levelled.is_none());
    desk.play(5.0, 0.3);
    desk.move_real(70.0);
    desk.slide(30.0);
    desk.select(&headphones());
    desk.select(&speakers());
    desk.quit();
    let mut desk = desk.next(&StartOptions::default());
    desk.h.start();
    desk.play(5.0, 0.0);
    assert!(desk.written().is_empty());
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

/// Headphones at their full level, not levelled, used with the slider at 20 %, over speakers
/// levelled and used at 80 %: the lane is on the headphones.
fn loud_speakers_and_quiet_headphones() -> Desk {
    let (mut desk, _) = levelled();
    desk.slide(80.0);
    desk.play(1.2, 0.3);
    desk.set(&headphones().id, at(100.0, -65.0, 0.0));
    desk.select(&headphones());
    desk.slide(20.0);
    desk.play(1.2, 0.3);
    assert!(near(desk.music(), -23.97));
    desk
}

#[test]
fn a_levelled_device_s_slider_is_not_carried_onto_one_that_is_not_levelled() {
    let loud = at(80.0, -96.0, 0.0).master;
    let quiet = at(20.0, -96.0, 0.0).master;
    let mut desk = loud_speakers_and_quiet_headphones();
    for again in [false, true, true] {
        desk.select(&speakers());
        assert!(near(desk.music(), loud), "{}", desk.music());
        if again {
            // After a restart of CrossFX the file knows it.
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.h.start();
            desk.play(2.0, 0.0);
            assert!(near(desk.music(), loud), "{}", desk.music());
        }
        desk.loudest();
        desk.h.send(UiToAudio::SelectDevice {
            node_name: headphones().id,
            direction: OUT,
        });
        assert!(near(desk.music(), quiet), "{}", desk.music());
        // What the user does with the slider there is theirs, through a restart of the stream.
        desk.slide(50.0);
        desk.play(1.2, 0.3);
        desk.start_again();
        assert!(near(desk.music(), at(50.0, -96.0, 0.0).master));
        desk.slide(20.0);
    }
    // A slider turned down on the speakers is not turned up for the headphones.
    desk.select(&speakers());
    desk.slide(5.0);
    desk.select(&headphones());
    assert!(near(desk.music(), at(5.0, -96.0, 0.0).master));
}

#[test]
fn a_levelled_device_that_does_not_start_leaves_the_others_as_loud() {
    let mut desk = loud_speakers_and_quiet_headphones();
    desk.loudest();
    desk.h.fake().refuses = Some(speakers().id);
    desk.h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    desk.h.fake().refuses = None;
    desk.play(0.4, 0.3);
    desk.select(&headphones());
    assert!(near(desk.music(), -23.97), "{}", desk.music());
}

#[test]
fn a_virtual_device_that_stays_up_has_the_lane_held_for_the_other_devices() {
    let mut desk = loud_speakers_and_quiet_headphones();
    desk.select(&speakers());
    // The speakers are lowered, and the slider refuses.
    let next = desk.written().len() + 1;
    desk.mixer().refused = (next..next + 50).collect();
    desk.select(&headphones());
    assert!(near(desk.level(&fxsound().id).master, -3.3));
    assert!(near(desk.music(), -23.97), "{}", desk.music());
    // Followed again once it has been down there, and then it is the user's.
    desk.slide(10.0);
    desk.slide(40.0);
    desk.mixer().refused.clear();
    desk.start_again();
    assert!(near(desk.music(), at(40.0, -96.0, 0.0).master));
}

#[test]
fn stop_leaves_the_slider_up_for_its_own_device_only() {
    let mut desk = loud_speakers_and_quiet_headphones();
    desk.select(&speakers());
    let loud = desk.music();
    desk.h.send(UiToAudio::StopLevelling(speakers().id));
    assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
    assert!(desk.level(&fxsound().id).master.abs() < 0.01);
    desk.start_again();
    assert!(near(desk.music(), loud), "{}", desk.music());
    desk.quit();
    desk = desk.next(&StartOptions::default());
    desk.h.start();
    desk.play(1.0, 0.3);
    assert!(near(desk.music(), loud), "{}", desk.music());
    desk.select(&headphones());
    assert!(near(desk.music(), -23.97), "{}", desk.music());
    // What CrossFX lowered it by for the headphones, the speakers get back.
    desk.select(&speakers());
    assert!(near(desk.music(), loud), "{}", desk.music());
    desk.select(&headphones());
    assert!(near(desk.music(), -23.97), "{}", desk.music());
    // Moved by hand, it is the slider of all of them.
    desk.slide(30.0);
    desk.play(1.2, 0.3);
    assert!(desk.h.fake().levels.levelled.is_none(), "nothing left");
    desk.select(&speakers());
    assert!(near(
        desk.level(&fxsound().id).master,
        at(30.0, -96.0, 0.0).master
    ));
}

#[test]
fn the_default_on_the_levelled_device_itself_is_no_louder() {
    for ranked in [true, false] {
        for (percent, by_hand) in [(20.0, 100.0), (60.0, 100.0), (60.0, 50.0)] {
            let (mut desk, _) = levelled();
            if ranked {
                desk.h.send(UiToAudio::SetDevicePriority {
                    direction: OUT,
                    names: vec![speakers().id],
                    new_devices_first: false,
                });
            }
            desk.slide(percent);
            desk.move_real(by_hand);
            desk.play(1.2, 0.3);
            let before = desk.music();
            desk.pick_in_windows(&speakers());
            desk.loudest();
            assert!(near(desk.music(), before), "heard of: {}", desk.music());
            assert!(near(desk.heard(), before), "the lane makes up for it");
            for peak in [0.3, 0.0, 0.3] {
                desk.play(4.0, peak);
                assert!(near(desk.music(), before), "{ranked}: {}", desk.music());
                assert!(near(desk.heard(), before), "{ranked}: {}", desk.heard());
            }
            // With a ranking the default stays there, and the device down.
            let real = desk.level(&speakers().id).master;
            assert!(near(real, if ranked { before } else { 0.0 }), "{real}");
            desk.quit();
            assert!(near(desk.music(), before));
            assert!(desk.loudest() <= before + TOLERANCE);
        }
    }
}

/// The levelled speakers, down and waiting for a silence: picked in Windows with a ranking that
/// leaves the default there, or after a start with another program playing to them.
fn waiting(picked: bool) -> Desk {
    let (mut desk, _) = levelled();
    if picked {
        desk.h.send(UiToAudio::SetDevicePriority {
            direction: OUT,
            names: vec![speakers().id],
            new_devices_first: false,
        });
        desk.pick_in_windows(&speakers());
    } else {
        desk.quit();
        desk = desk.next(&StartOptions::default());
        desk.h.fake().playing.insert(speakers().id, vec![77]);
        desk.h.start();
    }
    desk.play(1.0, 0.3);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    desk
}

#[test]
fn a_device_turned_to_100_percent_and_down_by_hand_stays_down() {
    for picked in [true, false] {
        let mut desk = waiting(picked);
        desk.move_real(100.0);
        desk.play(4.0, 0.0);
        assert_eq!(desk.level(&speakers().id).master, 0.0);
        desk.move_real(20.0);
        desk.h.fake().playing.clear();
        for peak in [0.0, 0.3, 0.0] {
            desk.play(5.0, peak);
            let real = desk.level(&speakers().id).master;
            assert!(near(real, -23.97), "{picked}: {real}");
            assert!(near(desk.heard(), -23.97), "{picked}: {}", desk.heard());
        }
        desk.quit();
        assert!(near(desk.music(), -23.97), "{picked}");
    }
}

#[test]
fn a_device_moved_just_before_the_beat_is_not_put_back() {
    for percents in [[10.0, 5.0], [100.0, 10.0], [50.0, 20.0]] {
        let mut desk = waiting(true);
        for percent in percents {
            // Windows' notification is not here yet.
            desk.set(&speakers().id, at(percent, -65.0, 0.0));
            desk.play(5.0, 0.0);
            let real = desk.level(&speakers().id).master;
            assert!(near(real, at(percent, -65.0, 0.0).master), "{real}");
            desk.h.event(Event::RealVolume);
            assert!(near(desk.heard(), real), "{}", desk.heard());
        }
    }
}

#[test]
fn a_device_back_from_0_percent_is_as_loud_as_it_stands() {
    let half = at(50.0, -65.0, 0.0).master;
    for picked in [true, false] {
        // The slider too is turned down by some, which is kept.
        for lane in [0.0, -10.0] {
            let mut desk = waiting(picked);
            let mut slider = at(20.0, -96.0, 0.0);
            slider.master += lane;
            slider.channels = vec![slider.master; 2];
            slider.scalar = self::slider(slider.master, -96.0, 0.0);
            desk.set(&fxsound().id, slider);
            desk.h.event(Event::Volume(OUT));
            for _ in 0..2 {
                desk.move_real(0.0);
                desk.play(5.0, 0.0);
                assert_eq!(desk.heard(), f32::NEG_INFINITY);
                desk.move_real(50.0);
                assert!(near(desk.heard(), half + lane), "{}", desk.heard());
                assert!(near(desk.level(&fxsound().id).master, half + lane));
            }
            desk.play(2.0, 0.3);
            desk.quit();
            assert!(near(desk.music(), half + lane), "{}", desk.music());
        }
    }
}

#[test]
fn a_device_lowered_to_0_percent_by_crossfx_is_as_loud_as_it_is_turned_up_to() {
    let half = at(50.0, -65.0, 0.0).master;
    for anew in [false, true] {
        // Windows' slider is at 0 % as the speakers are picked, or as CrossFX quits.
        let (mut desk, _) = levelled();
        desk.slide(0.0);
        desk.play(1.2, 0.3);
        if anew {
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.h.fake().playing.insert(speakers().id, vec![77]);
            desk.h.start();
        } else {
            desk.h.send(UiToAudio::SetDevicePriority {
                direction: OUT,
                names: vec![speakers().id],
                new_devices_first: false,
            });
            desk.pick_in_windows(&speakers());
        }
        desk.play(5.0, 0.0);
        assert_eq!(desk.level(&speakers().id).scalar, 0.0);
        assert_eq!(desk.heard(), f32::NEG_INFINITY);
        desk.move_real(50.0);
        desk.play(2.0, 0.3);
        assert!(near(desk.heard(), half), "{anew}: {}", desk.heard());
        desk.quit();
        assert!(near(desk.music(), half), "{anew}: {}", desk.music());
    }
}

#[test]
fn a_slider_at_0_percent_stays_silent_as_the_device_is_moved() {
    let mut desk = waiting(false);
    desk.slide(0.0);
    for percent in [50.0, 0.0, 80.0, 100.0] {
        desk.move_real(percent);
        desk.play(5.0, 0.0);
        assert!(desk.heard() < -60.0, "{percent}: {}", desk.heard());
    }
}

#[test]
fn a_virtual_device_that_goes_leaves_the_levelled_one_down() {
    for told in [true, false] {
        let (mut desk, _) = levelled();
        let before = desk.music();
        desk.mixer().devices.remove(&fxsound().id);
        if told {
            desk.pick_in_windows(&speakers());
            assert!(near(desk.music(), before), "{}", desk.music());
        } else {
            // The stream ends first: lowered then, before the endpoints are read.
            let ended = Event::StreamEnded {
                direction: OUT,
                generation: desk.h.engine.lanes.output.generation,
            };
            let now = desk.h.now;
            desk.h.engine.event(ended, now);
            assert!(near(desk.level(&speakers().id).master, before));
            continue;
        }
        desk.goes(vec![speakers(), headphones(), microphone()]);
        assert!(near(desk.level(&speakers().id).master, before));
    }
}

#[test]
fn level_does_nothing_while_the_default_is_on_the_device() {
    for between in [false, true] {
        let mut desk = Desk::new(100.0, 20.0);
        desk.h.send(UiToAudio::SetDevicePriority {
            direction: OUT,
            names: vec![speakers().id],
            new_devices_first: false,
        });
        if between {
            desk.click();
        }
        desk.pick_in_windows(&speakers());
        desk.h.event(Event::Devices);
        if !between {
            desk.click();
        }
        desk.play(2.0, 0.0);
        assert_eq!(desk.outcomes(), [Levelled::InUse]);
        assert!(!desk.written().contains(&speakers().id));
        assert!(near(desk.music(), -23.97) && near(desk.heard(), -23.97));
    }
}

#[test]
fn a_device_back_at_another_level_is_as_loud_as_the_slider_had_it() {
    // The lane plays elsewhere meanwhile, or has nowhere to go.
    for elsewhere in [true, false] {
        for seconds in [0.4, 8.0] {
            for (by_hand, back) in [(100.0, 80.0), (70.0, 100.0), (100.0, 60.0)] {
                let (mut desk, _) = levelled();
                desk.move_real(by_hand);
                desk.play(1.2, 0.3);
                let before = desk.heard();
                let mut left = vec![headphones(), fxsound(), microphone()];
                if !elsewhere {
                    left.remove(0);
                }
                desk.replug(left, seconds, back);
                desk.select(&speakers());
                let (now, case) = (desk.heard(), (elsewhere, seconds, by_hand, back));
                assert!(near(now, before), "{case:?}: {now} for {before}");
            }
        }
    }
    // Moved while the lane played elsewhere: no louder, and quieter if it was turned down.
    for (percent, heard) in [(80.0, -23.97), (10.0, at(10.0, -65.0, 0.0).master)] {
        let (mut desk, _) = levelled();
        desk.select(&headphones());
        desk.set(&speakers().id, at(percent, -65.0, 0.0));
        desk.select(&speakers());
        assert!(near(desk.heard(), heard), "{percent}: {}", desk.heard());
    }
    // Windows' audio service starts anew, and the driver with it.
    let (mut desk, _) = levelled();
    let there = std::mem::take(&mut desk.mixer().devices);
    desk.h.fake().service_gone = true;
    desk.goes(vec![speakers(), headphones(), fxsound(), microphone()]);
    desk.play(1.0, 0.3);
    desk.mixer().devices = there;
    desk.set(&speakers().id, at(80.0, -65.0, 0.0));
    desk.h.fake().service_gone = false;
    desk.play(10.0, 0.3);
    assert!(near(desk.heard(), -23.97), "{}", desk.heard());
    // Back while the power is off: lowered too.
    let (mut desk, _) = levelled();
    desk.goes(vec![headphones(), fxsound(), microphone()]);
    desk.play(5.0, 0.3);
    desk.power(false);
    desk.set(&speakers().id, at(80.0, -65.0, 0.0));
    desk.h.fake().endpoints = vec![speakers(), headphones(), fxsound(), microphone()];
    desk.h.event(Event::Devices);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    // Set with the power off, where it plays without CrossFX: the user's, up or down.
    for percent in [60.0, 10.0] {
        let (mut desk, _) = levelled();
        desk.power(false);
        desk.move_real(percent);
        desk.power(true);
        desk.play(1.0, 0.3);
        assert!(near(desk.heard(), at(percent, -65.0, 0.0).master));
    }
}

#[test]
fn no_device_goes_up_that_the_record_cannot_name() {
    let mut desk = Desk::new(100.0, 20.0);
    desk.mixer().full_disk = true;
    desk.click();
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Failed]);
    assert!(!desk.written().contains(&speakers().id));
    assert!(near(desk.heard(), -23.97));
    assert!(!desk.h.engine.is_levelled(&speakers().id));
    // At a start the device stays down, and the lane makes up for it.
    let (mut desk, _) = levelled();
    desk.quit();
    let mut desk = desk.next(&StartOptions::default());
    desk.mixer().full_disk = true;
    desk.h.start();
    desk.play(3.0, 0.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
    assert!(near(desk.heard(), -23.97));
    desk.slide(60.0);
    assert!(near(desk.level(&speakers().id).master, -23.97));
}

#[test]
fn a_device_with_a_short_range_goes_as_low_as_it_can() {
    let short = || {
        let mut desk = Desk::with(at(100.0, -96.0, 0.0), at(20.0, -30.0, 0.0));
        desk.click();
        desk.play(1.0, 0.3);
        assert_eq!(desk.outcomes(), [Levelled::Done]);
        desk.slide(4.0);
        desk.play(1.2, 0.3);
        desk
    };
    let heard = at(4.0, -96.0, 0.0).master;
    let mut desk = short();
    assert!(!desk.h.engine.lower(&speakers().id), "not what was heard");
    assert_eq!(desk.level(&speakers().id).master, -30.0);
    // The slider keeps what the device cannot go down by.
    for stops in [false, true] {
        let mut desk = short();
        if stops {
            desk.h.send(UiToAudio::StopLevelling(speakers().id));
            assert_eq!(desk.outcomes(), [Levelled::Stopped]);
            assert!(near(desk.level(&fxsound().id).master, heard + 30.0));
        } else {
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.h.start();
            desk.play(1.0, 0.3);
        }
        assert!(near(desk.heard(), heard), "{stops}: {}", desk.heard());
    }
}

#[test]
fn a_channel_turned_off_in_windows_stays_off() {
    let mut left = at(20.0, -65.0, 0.0);
    left.channels[1] -= 7.5;
    let mut desk = Desk::with(at(100.0, -96.0, 0.0), left);
    desk.click();
    desk.play(1.0, 0.3);
    let mut off = desk.level(&speakers().id);
    off.channels[1] = -65.0;
    desk.set(&speakers().id, off);
    desk.h.event(Event::RealVolume);
    for percent in [20.0, 1.5, 60.0] {
        desk.slide(percent);
        desk.quit();
        assert_eq!(desk.level(&speakers().id).channels[1], -65.0, "{percent}");
        desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.play(2.0, 0.0);
        assert_eq!(desk.level(&speakers().id).channels, [0.0, -65.0]);
    }
}

/// The sequence of 1.1.2's live check (lc2): the slider at 100 %, the speakers at 42 % levelled, quit,
/// start, killed, start, "Stop", quit, start on the headphones, which are not levelled. A start may
/// come to the device saved in the settings by way of another one: the engine starts by the ranking.
#[test]
fn the_slider_of_the_other_devices_outlives_a_start_that_passes_by_them() {
    let headphones_at = at(30.0, -65.0, 0.0).master;
    for passes in [false, true] {
        for slid in [None, Some(30.0)] {
            let mut desk = Desk::new(100.0, 42.0);
            let heard = desk.music();
            desk.click();
            desk.play(1.0, 0.3);
            assert_eq!(desk.outcomes(), [Levelled::Done]);
            for killed in [false, true] {
                if !killed {
                    desk.quit();
                }
                desk = desk.next(&StartOptions::default());
                if passes {
                    desk.pass_by(&headphones(), 0.4);
                } else {
                    desk.h.start();
                }
                desk.select(&speakers());
                assert!(near(desk.music(), heard), "{passes}: {}", desk.music());
            }
            if let Some(percent) = slid {
                desk.slide(percent);
                desk.play(1.2, 0.3);
            }
            let heard = desk.music();
            desk.loudest();
            desk.h.send(UiToAudio::StopLevelling(speakers().id));
            assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
            assert!(near(desk.music(), heard));
            assert!(desk.loudest() <= heard + TOLERANCE);
            desk.quit();
            desk = desk.next(&StartOptions::default());
            desk.pass_by(&headphones(), 1.0);
            desk.select(&headphones());
            let slider = desk.level(&fxsound().id).master;
            assert!(near(slider, 0.0), "{passes} {slid:?}: {slider}");
            assert!(near(desk.music(), headphones_at), "{}", desk.music());
            assert!(desk.h.fake().levels.levelled.is_none(), "nothing left");
        }
    }
}

/// A third device that is not levelled, beside the speakers and the headphones.
fn with_a_third(desk: &mut Desk) -> Endpoint {
    let mut third = headphones();
    "{0.0.0.00000000}.{third}".clone_into(&mut third.id);
    desk.set(&third.id, at(50.0, -65.0, 0.0));
    desk.h.fake().endpoints = vec![
        speakers(),
        headphones(),
        third.clone(),
        fxsound(),
        microphone(),
    ];
    desk.h.event(Event::Devices);
    desk.select(&speakers());
    third
}

/// After "Stop" for the speakers, the slider is at 100 % for them. A start that passes by the
/// headphones, or a while spent there, lowers it for those, and it comes back for the speakers. So it
/// does for a device that never had it lower, and nothing is ever louder than it was.
#[test]
fn the_slider_comes_back_from_where_crossfx_lowered_it_for_another_device() {
    for (percent, listened) in [(50.0, false), (100.0, true), (50.0, true)] {
        let case = format!("{percent} %, listened to: {listened}");
        let mut desk = Desk::new(percent, 42.0);
        let third = with_a_third(&mut desk);
        let heard = desk.music();
        let others = desk.level(&fxsound().id).master;
        desk.click();
        desk.play(1.0, 0.3);
        if listened {
            desk.select(&headphones());
            desk.play(5.0, 0.3);
            desk.select(&speakers());
        }
        let quiet = if listened { heard } else { others };
        desk.h.send(UiToAudio::StopLevelling(speakers().id));
        assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
        for seconds in [0.4, 5.0, 0.4] {
            desk.quit();
            desk = desk.next(&StartOptions::default());
            let slider = desk.pass_by(&headphones(), seconds);
            assert!(near(slider, quiet), "{case}: {slider}");
            desk.loudest();
            desk.select(&speakers());
            assert!(near(desk.music(), heard), "{case}: {}", desk.music());
            assert!(near(desk.level(&fxsound().id).master, 0.0), "{case}");
            let most = heard.max(quiet + desk.level(&headphones().id).master);
            assert!(desk.loudest() <= most + TOLERANCE, "{case}");
        }
        for device in [headphones(), third, headphones(), speakers()] {
            desk.select(&device);
            let slider = desk.level(&fxsound().id).master;
            let own = match &device {
                it if it.id == speakers().id => 0.0,
                it if it.id == headphones().id => quiet,
                _ => others,
            };
            assert!(near(slider, own), "{case}: {slider} for {own}");
        }
        // Moved by somebody while CrossFX was not there: it stays where it is.
        desk.select(&headphones());
        desk.quit();
        desk.set(&fxsound().id, at(10.0, -96.0, 0.0));
        let mut desk = desk.next(&StartOptions::default());
        desk.h.start();
        desk.select(&speakers());
        let slider = desk.level(&fxsound().id).master;
        assert!(
            near(slider, at(10.0, -96.0, 0.0).master),
            "{case}: {slider}"
        );
    }
}

/// A start that only passes by a levelled device leaves the slider of the one it goes to; one that
/// was listened to there does not turn the other up.
#[test]
fn a_levelled_device_that_a_start_passes_by_takes_no_slider_down() {
    for (seconds, slid) in [(0.4, false), (0.4, true), (5.0, false)] {
        let mut desk = Desk::new(100.0, 20.0);
        let third = with_a_third(&mut desk);
        desk.click();
        desk.play(1.0, 0.3);
        let quiet = desk.level(&fxsound().id).master;
        desk.select(&third);
        desk.slide(90.0);
        desk.play(1.2, 0.3);
        let ninety = desk.level(&fxsound().id).master;
        for _ in 0..2 {
            desk.quit();
            desk = desk.next(&StartOptions::default());
            let mut left = desk.pass_by(&speakers(), seconds);
            assert!(near(left, quiet));
            if slid {
                desk.select(&speakers());
                desk.slide(10.0);
                left = desk.level(&fxsound().id).master;
            }
            desk.select(&third);
            let slider = desk.level(&fxsound().id).master;
            let own = if slid || seconds > 3.0 { left } else { ninety };
            assert!(near(slider, own), "{seconds} {slid}: {slider} for {own}");
            if slid || seconds > 3.0 {
                break;
            }
        }
    }
}

/// Turned down on the speakers after their "Stop", the slider is as low there again, whatever the
/// other devices had it at meanwhile.
#[test]
fn a_stopped_device_turned_down_by_hand_never_comes_back_louder() {
    for stops_both in [false, true] {
        let mut desk = Desk::new(100.0, 42.0);
        let third = with_a_third(&mut desk);
        desk.click();
        desk.play(1.0, 0.3);
        desk.select(&headphones());
        desk.h.send(UiToAudio::LevelOutput(headphones().id));
        desk.play(1.0, 0.3);
        desk.slide(100.0);
        desk.play(1.2, 0.3);
        desk.select(&speakers());
        desk.h.send(UiToAudio::StopLevelling(speakers().id));
        desk.slide(20.0);
        desk.play(1.2, 0.3);
        let night = desk.music();
        desk.select(&headphones());
        if stops_both {
            desk.h.send(UiToAudio::StopLevelling(headphones().id));
            assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
        }
        desk.select(&third);
        assert!(near(desk.level(&fxsound().id).master, 0.0));
        desk.quit();
        desk = desk.next(&StartOptions::default());
        desk.pass_by(&third, 0.4);
        desk.select(&speakers());
        assert!(near(desk.music(), night), "{} for {night}", desk.music());
    }
}

/// What was listened to on a device that is not levelled is how loud that device is, and nothing
/// later makes it louder; the others keep theirs.
#[test]
fn a_device_listened_to_at_a_levelled_one_s_slider_stays_as_quiet() {
    for (killed, slid) in [(false, None), (true, None), (false, Some(60.0))] {
        let (mut desk, _) = levelled();
        let quiet = desk.level(&fxsound().id).master;
        desk.select(&headphones());
        assert!(
            near(desk.level(&fxsound().id).master, quiet),
            "never raised"
        );
        desk.play(5.0, 0.3);
        if let Some(percent) = slid {
            // By hand: the slider of all of them.
            desk.slide(percent);
            desk.play(0.2, 0.3);
        }
        let left = desk.level(&fxsound().id).master;
        if killed {
            desk = desk.next(&StartOptions::default());
            desk.h.start();
            desk.play(0.4, 0.0);
        }
        desk.select(&speakers());
        desk.h.send(UiToAudio::StopLevelling(speakers().id));
        assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
        let before = desk.level(&fxsound().id).master;
        assert!(near(before, 0.0));
        desk.select(&headphones());
        let slider = desk.level(&fxsound().id).master;
        assert!(near(slider, left), "{killed} {slid:?}: {slider} for {left}");
        desk.start_again();
        assert!(near(desk.level(&fxsound().id).master, left));
        // Theirs to turn up, for good.
        desk.slide(90.0);
        desk.play(1.2, 0.3);
        desk.select(&speakers());
        desk.select(&headphones());
        let ninety = at(90.0, -96.0, 0.0).master;
        assert!(near(desk.level(&fxsound().id).master, ninety));
        assert!(desk.h.fake().levels.levelled.is_none(), "nothing left");
    }
}

/// Two levelled devices and a third, at 100 % of the slider, which a start only passes by.
#[test]
fn two_levelled_devices_leave_the_third_s_slider_alone() {
    let mut third = headphones();
    "{0.0.0.00000000}.{third}".clone_into(&mut third.id);
    let all = || {
        vec![
            speakers(),
            headphones(),
            third.clone(),
            fxsound(),
            microphone(),
        ]
    };
    let mut desk = Desk::new(100.0, 42.0);
    desk.set(&third.id, at(50.0, -65.0, 0.0));
    desk.h.fake().endpoints = all();
    desk.h.event(Event::Devices);
    desk.select(&speakers());
    desk.click();
    desk.play(1.0, 0.3);
    desk.select(&headphones());
    // Not listened to there: the click takes the slider as it stands, and the third keeps its own.
    desk.h.send(UiToAudio::LevelOutput(headphones().id));
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Done; 2]);
    for _ in 0..3 {
        desk.quit();
        desk = desk.next(&StartOptions::default());
        desk.pass_by(&third, 0.4);
        for device in [speakers(), headphones()] {
            desk.select(&device);
        }
    }
    for device in [headphones(), speakers()] {
        desk.select(&device);
        desk.loudest();
        let heard = desk.music();
        desk.h.send(UiToAudio::StopLevelling(device.id));
        assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
        assert!(desk.loudest() <= heard + TOLERANCE);
    }
    desk.select(&third);
    assert!(near(desk.level(&fxsound().id).master, 0.0));
}

/// A "Level" that does not come about leaves the kept slider as it was.
#[test]
fn a_failed_level_on_another_device_forgets_no_slider() {
    let (mut desk, _) = levelled();
    desk.select(&headphones());
    let writes = desk.written().len();
    desk.mixer().refused = vec![writes + 1];
    desk.h.send(UiToAudio::LevelOutput(headphones().id));
    desk.play(1.4, 0.0);
    assert_eq!(desk.outcomes().last(), Some(&Levelled::Failed));
    desk.select(&speakers());
    desk.h.send(UiToAudio::StopLevelling(speakers().id));
    desk.select(&headphones());
    assert!(near(desk.level(&fxsound().id).master, 0.0));
}

/// "Stop" for a second device leaves the first its slider too.
#[test]
fn stop_for_two_devices_lowers_neither_s_slider() {
    let mut desk = loud_speakers_and_quiet_headphones();
    let mut third = headphones();
    "{0.0.0.00000000}.{third}".clone_into(&mut third.id);
    desk.set(&third.id, at(42.0, -65.0, 0.0));
    desk.h.fake().endpoints = vec![
        speakers(),
        headphones(),
        third.clone(),
        fxsound(),
        microphone(),
    ];
    desk.h.event(Event::Devices);
    desk.select(&third);
    desk.h.send(UiToAudio::LevelOutput(third.id.clone()));
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes().last(), Some(&Levelled::Done));
    let mut heard = Vec::new();
    for device in [speakers(), third] {
        desk.select(&device);
        heard.push((device.clone(), desk.music()));
        desk.h.send(UiToAudio::StopLevelling(device.id));
        assert_eq!(desk.outcomes().last(), Some(&Levelled::Stopped));
    }
    for (device, heard) in &heard {
        desk.select(device);
        assert!(near(desk.level(&fxsound().id).master, 0.0));
        assert!(near(desk.music(), *heard), "{}", desk.music());
    }
    desk.select(&headphones());
    assert!(near(desk.music(), -23.97), "{}", desk.music());
}

/// What Settings > Audio's row goes by: whether there is something to level, and whether the sound
/// goes through the lane, told as they change.
#[test]
fn the_room_to_level_and_a_bypassed_lane_are_told() {
    let mut desk = Desk::new(100.0, 70.0);
    let quiet = |desk: &mut Desk| {
        let told = desk.last_told().map(|told| told.quiet);
        told.map(|quiet| (quiet.room, quiet.bypassed, quiet.low))
    };
    desk.play(0.4, 0.3);
    assert_eq!(quiet(&mut desk), Some((Some(true), false, false)));
    desk.move_real(100.0);
    assert_eq!(quiet(&mut desk), Some((Some(false), false, false)));
    desk.move_real(95.0);
    assert_eq!(
        quiet(&mut desk),
        Some((Some(false), false, false)),
        "0.8 dB"
    );
    desk.move_real(90.0);
    assert_eq!(quiet(&mut desk), Some((Some(true), false, false)));
    // "Level" works there too, with nobody told of a low device.
    let heard = desk.music();
    desk.loudest();
    desk.click();
    desk.play(1.0, 0.3);
    assert_eq!(desk.outcomes(), [Levelled::Done]);
    assert!(near(desk.music(), heard) && desk.loudest() <= heard + TOLERANCE);
    desk.pick_in_windows(&headphones());
    desk.h.engine.publish_real_output();
    let told = quiet(&mut desk).expect("told");
    assert!(told.1);
}

// ---- the APO mode ------------------------------------------------------------------------------

/// The effect set up on the speakers.
fn effect_on_the_speakers() -> crate::wasapi::apo::ApoProbe {
    super::apo_mode::usable_probe(&[speakers().id.as_str()])
}

/// The output mode, as the user chooses it.
fn choose(desk: &mut Desk, mode: AudioMode) {
    desk.h.send(UiToAudio::SetAudioMode(mode));
}

#[test]
fn a_levelled_device_is_as_loud_in_apo_mode_and_back_from_it() {
    // The slider the lane is left at, music or silence around the changes, and where the user
    // turns the speakers in APO mode.
    for (percent, peak, turned) in [
        (100.0, 0.3, None),
        (100.0, 0.0, None),
        (60.0, 0.3, Some(30.0)),
        (8.0, 0.3, None),
        (60.0, 0.0, Some(80.0)),
    ] {
        let case = format!("{percent}, {peak}, {turned:?}");
        let (mut desk, _) = levelled();
        desk.slide(percent);
        desk.play(1.2, peak);
        let before = desk.music();
        desk.loudest();
        let writes = desk.written().len();
        desk.h.fake().apo_probe = effect_on_the_speakers();

        choose(&mut desk, AudioMode::Apo);
        desk.play(4.0, peak);
        let mode = desk.h.engine.mode.as_ref().and_then(|mode| mode.effective);
        assert_eq!(mode, Some(Entry::Apo), "{case}");
        assert_eq!(desk.h.defaults(OUT), all_roles(&speakers().id), "{case}");
        // No lane is left to make up for the level: the device itself is at what was heard.
        assert!(desk.h.engine.lanes.output.stream.is_none());
        let real = desk.level(&speakers().id).master;
        assert!(near(real, before), "{case}: {real} for {before}");
        assert!(
            desk.written()[writes..]
                .iter()
                .all(|id| *id == speakers().id),
            "{case}: only the device itself is moved"
        );
        assert!(desk.loudest() <= before + TOLERANCE, "{case}: louder");
        assert!(near(desk.music(), before), "{case}");

        let mut expected = before;
        if let Some(turned) = turned {
            desk.move_real(turned);
            desk.play(1.0, peak);
            expected = desk.level(&speakers().id).master;
            assert!(near(desk.music(), expected), "{case}: the user's own");
            desk.loudest();
        }
        choose(&mut desk, AudioMode::Auto);
        desk.play(6.0, peak);
        assert!(desk.h.engine.lanes.output.stream.is_some(), "{case}");
        let (heard, loudest) = (desk.music(), desk.loudest());
        assert!(near(heard, expected), "{case}: {heard} for {expected}");
        assert!(loudest <= expected + TOLERANCE, "{case}: {loudest}");
    }
}

#[test]
fn a_device_a_killed_run_left_up_is_lowered_as_the_next_one_starts_in_apo_mode() {
    let (mut desk, _) = levelled();
    let before = desk.music();
    assert!(desk.level(&speakers().id).master > before + TOLERANCE);
    // Killed in the lane, and on its way into APO mode: every step of that.
    let devices = desk.mixer().devices.clone();
    let up = (devices, desk.h.fake().levels.clone());
    desk.h.fake().apo_probe = effect_on_the_speakers();
    choose(&mut desk, AudioMode::Apo);
    desk.play(4.0, 0.3);
    let mut moments = std::mem::take(&mut desk.mixer().moments);
    moments.push(up);
    for (devices, levels) in moments {
        // Windows' default as the killed run left it, or moved to the speakers since.
        for default in [fxsound(), speakers()] {
            let mut h = harness_recorded(
                vec![speakers(), headphones(), fxsound(), microphone()],
                all_roles(&default.id),
                all_roles(&microphone().id),
                &StartOptions {
                    audio_mode: AudioMode::Apo,
                    ..StartOptions::default()
                },
                PerDirection {
                    output: Some(fxsound().id),
                    input: None,
                },
            );
            h.fake().gain = None;
            h.fake().apo_probe = effect_on_the_speakers();
            h.fake().levels = levels.clone();
            h.engine.levels = level::parse(&level::render(&levels));
            let mixer = Arc::clone(&h.fake().mixer);
            {
                let mut mixer = mixer.lock().expect("the mixer");
                mixer.devices.clone_from(&devices);
                mixer.default.clone_from(&default.id);
                mixer.loudest = f32::NEG_INFINITY;
            }
            let mut after = Desk { h, mixer };
            after.h.start();
            // The device the settings keep, which the application names at its start.
            after.h.send(UiToAudio::SelectDevice {
                node_name: speakers().id,
                direction: OUT,
            });
            // Past the engine's patience with a default left on a virtual device: the calls' one.
            after.play(4.0, 0.3);
            let mode = after.h.engine.mode.as_ref().and_then(|mode| mode.effective);
            assert_eq!(mode, Some(Entry::Apo));
            assert_eq!(after.h.defaults(OUT), all_roles(&speakers().id));
            let (heard, loudest) = (after.music(), after.loudest());
            assert!(near(heard, before), "{heard} for {before}, {levels:?}");
            // Between the kill and the start nobody was there to lower it: not CrossFX's sound.
            if default == fxsound() {
                assert!(loudest <= before + TOLERANCE, "{loudest} for {before}");
            }
        }
    }
}
