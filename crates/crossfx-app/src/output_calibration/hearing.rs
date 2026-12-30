//! The window's side of the hearing check (design R-1): it plays the tones `crossfx_dsp::hearing`
//! asks for one by one, takes the answers, and shows, compares and saves the gains that come of them.
//!
//! **A tone is only ever the answer to something the user pressed**: the first one to Start, every
//! other to the answer before it, after a pause of its own length each time, so that no rhythm
//! gives away what comes. Whatever stops a tone — Stop, Escape, the window hidden, the power, an
//! effect that no longer answers — stops the check, and only "Continue" goes on, with the same tone.
//!
//! **How loud** is not this file's to say: every tone is `ProbeSound::Tone`, whose ceiling is in the
//! probe itself (−42 dBFS RMS, also on loudspeakers), and which is only turned down from there.
//! Nothing here writes a volume. With a volume leveller behind CrossFX, which would turn quiet
//! tones up again, the check is not offered at all.
//!
//! **One volume.** Thresholds compare only when every tone was heard at the same volume and through
//! the same path. A change of either ([`Conditions`], [`Wizard::tone_volume`]) starts the check
//! again; what was answered is dropped.
//!
//! **What somebody hears is their own.** The answers live in [`State`] while the window is open, and
//! the thresholds found from them are kept in the settings file only, once they are saved. The
//! gains made from them are saved there too; in APO mode they are also written, unsaved ones from
//! the result page on, to the audio device's properties in Windows, where the effect reads them
//! with the rest of what it plays (`crossfx_core::apo_stages`). Nothing of any of it is logged,
//! reported in `--status` or printed by `Debug`.

use std::time::{Duration, Instant};

use crossfx_core::audio_mode::Entry;
use crossfx_core::calibration::{
    Compare, Ear, HEARING_BANDS, HEARING_HZ, HearingSpec, MeasureRefusal, OutputCalibration,
    ProbePhase, ProbeReport, ProbeSound, ProbeVolume, ResponseSpec, tone_fits,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_dsp::hearing::{
    EarTest, Look, Thresholds, Verdict, gains, profile_db, response_db, worth_a_look,
};
use crossfx_dsp::side_eq::SideDesigned;
use crossfx_ui::dialogs::output_calibration::hearing::{
    ANSWERS_DISAGREE, HEARD_SILENCE, NO_SOUND_HEARD, NO_SOUND_HEARD_HERE, NOTHING_LEFT,
    OUTPUT_CHANGED, VOLUME_CHANGED,
};
use crossfx_ui::dialogs::output_calibration::{
    HEARING_CHECK, HearingAction, HearingEar, HearingHint, HearingStage, HearingView, Listener,
    OcPage, PROCESSED_BY, SOUND_MUTED, TURN_UP, measure_refusal_text,
};

use super::{Command, Message, Wizard, fresh_draft, suggested};

/// The pause between an answer and the next tone: at least this, and up to this much more.
const PAUSE: Duration = Duration::from_millis(400);
const PAUSE_VARIES_MS: u64 = 600;

/// What every tone of a check is heard through, besides the volume.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Conditions {
    mode: Option<Entry>,
    fits: [bool; HEARING_BANDS],
    muted: bool,
}

/// What the page says over its buttons, of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    VolumeChanged,
    OutputChanged,
    TurnUp,
    HeardSilence,
    Disagree,
    NothingHeard,
}

/// What came of a check, and its graph.
#[derive(Clone, PartialEq)]
struct Outcome {
    at: [Thresholds; 2],
    spec: HearingSpec,
    curves: [Vec<(f32, f32)>; 2],
    points: [Vec<(f32, f32)>; 2],
    hint: Option<HearingHint>,
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outcome").finish_non_exhaustive()
    }
}

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    stage: HearingStage,
    listener: Option<Listener>,
    ear: HearingEar,
    test: Option<EarTest>,
    /// The left ear's thresholds, once it is done.
    left: Option<Thresholds>,
    /// The tone asked for and not over yet, by its request's generation.
    asked: Option<u32>,
    answerable: bool,
    /// A tone of this check has been answered.
    answered: bool,
    /// When the next tone is due.
    next_at: Option<Instant>,
    conditions: Option<Conditions>,
    volume: Option<ProbeVolume>,
    said: Option<Said>,
    outcome: Option<Outcome>,
    comparing: bool,
    /// The saved check is switched off because the profile and the full-range response leave it
    /// nothing to do, not by the user: once they do, it is switched on again.
    rests: bool,
}

impl State {
    /// In the middle of a check: the answers so far hold only while nothing changes.
    const fn under_way(&self) -> bool {
        matches!(
            self.stage,
            HearingStage::Asking
                | HearingStage::Paused
                | HearingStage::Break
                | HearingStage::Failed
        )
    }
}

impl Wizard {
    /// Whether the way to the page is shown: where there is a left and a right to ask, and the
    /// device can play the frequencies the result is measured from.
    pub(super) fn hearing_offered(&self) -> bool {
        self.layout.front_pair().is_some() && self.tones_that_fit()[..3].iter().all(|fits| *fits)
    }

    /// A tone is due, or the check waits for an answer: Escape stops the check, and does not close
    /// the window over minutes of answers.
    pub(super) fn hearing_runs(&self) -> bool {
        self.page == OcPage::Hearing && self.hearing.stage == HearingStage::Asking
    }

    /// The next tone waits for its moment: the window has to look at the clock until then.
    pub(super) fn hearing_is_due(&self) -> bool {
        self.hearing_runs() && self.hearing.next_at.is_some()
    }

    /// The output's rate; 48 kHz while none is known.
    pub(super) fn hearing_rate(&self) -> f64 {
        match self.context.rate {
            0 => 48_000.0,
            rate => f64::from(rate),
        }
    }

    fn tones_that_fit(&self) -> [bool; HEARING_BANDS] {
        let rate = self.hearing_rate();
        std::array::from_fn(|band| tone_fits(band as u8, rate))
    }

    fn hearing_conditions(&self) -> Conditions {
        Conditions {
            mode: self.context.mode,
            fits: self.tones_that_fit(),
            muted: self.context.muted,
        }
    }

    /// Why no tone can be played now, in the window's words.
    pub(super) fn no_tones(&self) -> Option<String> {
        self.silent_note().or_else(|| {
            if self.context.muted {
                Some(tr(SOUND_MUTED))
            } else if self.context.leveller {
                let product = self.context.processed_by.clone().unwrap_or_default();
                Some(measure_refusal_text(&MeasureRefusal::DeviceEffectActive(
                    product,
                )))
            } else {
                None
            }
        })
    }

    /// What the page's controls, and the start page's way to it and switch, ask for.
    pub(super) fn hearing_act(&mut self, action: HearingAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if let HearingAction::On(on) = action {
            return self.switch_hearing(on);
        }
        if action == HearingAction::Open {
            if self.page == OcPage::Start && self.hearing_offered() {
                self.hearing = State {
                    listener: self.listener,
                    rests: self.hearing.rests,
                    ..State::default()
                };
                self.go(OcPage::Hearing, &mut commands);
                // A channel check left halfway still plays what it was trying: the tones are heard
                // through what is saved, which is what the gains are added to.
                commands.push(Command::Preview(None));
            }
            return commands;
        }
        if self.page != OcPage::Hearing {
            return commands;
        }
        let can_play = self.no_tones().is_none();
        match (action, self.hearing.stage) {
            (HearingAction::Back, HearingStage::Prepare) => {
                self.hearing.stage = HearingStage::Intro;
                self.hearing.said = None;
            }
            (HearingAction::Back, _) => self.leave_hearing(&mut commands),
            (HearingAction::Listen(listener), HearingStage::Intro) => {
                self.hearing.listener = Some(listener);
            }
            (HearingAction::Next, HearingStage::Intro) => {
                if can_play && self.hearing.listener.is_some() {
                    self.hearing.stage = HearingStage::Prepare;
                }
            }
            (HearingAction::Start, HearingStage::Prepare) if can_play => {
                self.hearing.conditions = Some(self.hearing_conditions());
                self.hearing.answered = false;
                self.hearing.volume = None;
                self.hearing.left = None;
                self.hearing.ear = match self.hearing.listener {
                    Some(Listener::Headphones) => HearingEar::Left,
                    _ => HearingEar::Both,
                };
                commands.extend(self.ask_ear(now));
            }
            (HearingAction::Answer(heard), HearingStage::Asking) => {
                commands.extend(self.hearing_answer(heard, now));
            }
            (HearingAction::GoOn, HearingStage::Paused) if can_play => {
                self.hearing.stage = HearingStage::Asking;
                commands.extend(self.play_tone(now));
            }
            (HearingAction::GoOn, HearingStage::Break)
            | (HearingAction::TryAgain, HearingStage::Failed)
                if can_play =>
            {
                commands.extend(self.ask_ear(now));
            }
            (HearingAction::StartAgain, HearingStage::Paused | HearingStage::Silent) => {
                commands.extend(self.start_again(None));
            }
            (HearingAction::SkipEar, HearingStage::Silent) if self.can_skip_ear() => {
                commands.extend(self.ear_done(Thresholds::NOTHING));
            }
            (HearingAction::Compare(held), HearingStage::Result) => {
                if held != self.hearing.comparing {
                    self.hearing.comparing = held;
                    commands.extend(self.hearing_preview());
                }
            }
            (HearingAction::Save, HearingStage::Result) => self.save_hearing(&mut commands),
            (HearingAction::Remove, HearingStage::Intro | HearingStage::Result) => {
                self.remove_hearing(&mut commands);
            }
            _ => {}
        }
        commands
    }

    // ---- the tones --------------------------------------------------------------------------

    /// The ear from its beginning.
    fn ask_ear(&mut self, now: Instant) -> Vec<Command> {
        self.coin();
        let fits = (self.hearing.conditions).map_or_else(|| self.tones_that_fit(), |was| was.fits);
        let Some(test) = EarTest::new(fits, self.random) else {
            return Vec::new();
        };
        self.hearing.test = Some(test);
        self.hearing.stage = HearingStage::Asking;
        self.play_tone(now)
    }

    /// Play the tone the check stands at.
    fn play_tone(&mut self, now: Instant) -> Vec<Command> {
        let Some(tone) = self.hearing.test.as_ref().map(EarTest::tone) else {
            return Vec::new();
        };
        let ear = match self.hearing.ear {
            HearingEar::Left => Ear::Left,
            HearingEar::Right => Ear::Right,
            HearingEar::Both => Ear::Both,
        };
        self.hearing.said = None;
        self.message = None;
        self.hearing.next_at = None;
        self.hearing.answerable = false;
        let commands = self.play(
            ProbeSound::Tone {
                ear,
                hz: tone.hz,
                down: tone.down,
            },
            now,
        );
        self.hearing.asked = Some(self.generation);
        commands
    }

    fn hearing_answer(&mut self, heard: bool, now: Instant) -> Vec<Command> {
        if !std::mem::take(&mut self.hearing.answerable) {
            return Vec::new();
        }
        let Some(test) = self.hearing.test.as_mut() else {
            return Vec::new();
        };
        self.hearing.answered = true;
        let (stage, said) = match test.answer(heard) {
            None => {
                self.coin();
                let varies = Duration::from_millis((self.random >> 20) % PAUSE_VARIES_MS);
                self.hearing.next_at = Some(now + PAUSE + varies);
                return Vec::new();
            }
            Some(Verdict::Done(at)) => return self.ear_done(at),
            Some(Verdict::Unreliable) => (HearingStage::Failed, Said::HeardSilence),
            Some(Verdict::Disagree) => (HearingStage::Failed, Said::Disagree),
            Some(Verdict::NothingHeard) => (HearingStage::Silent, Said::NothingHeard),
        };
        self.hearing.test = None;
        self.hearing.stage = stage;
        self.hearing.said = Some(said);
        Vec::new()
    }

    /// The ear that heard nothing may be left out, unless there would be no ear left.
    fn can_skip_ear(&self) -> bool {
        match self.hearing.ear {
            HearingEar::Left => true,
            HearingEar::Right => self.hearing.left != Some(Thresholds::NOTHING),
            HearingEar::Both => false,
        }
    }

    /// The ear's thresholds are found: a break before the other one, or the result.
    fn ear_done(&mut self, at: Thresholds) -> Vec<Command> {
        self.hearing.test = None;
        self.hearing.said = None;
        let at = match (self.hearing.ear, self.hearing.left) {
            (HearingEar::Left, _) => {
                self.hearing.left = Some(at);
                self.hearing.ear = HearingEar::Right;
                self.hearing.stage = HearingStage::Break;
                return Vec::new();
            }
            (HearingEar::Right, left) => [left.unwrap_or(Thresholds::NOTHING), at],
            (HearingEar::Both, _) => [at, at],
        };
        let profile = self.saved.as_ref().map_or([0.0; HEARING_BANDS], profile_of);
        // Of the corrections only the profile was not in the tones' way: the full-range response was,
        // and is the same still.
        let spec = gains(&at.map(|ear| ear.saved()), &[profile; 2]);
        let [curves, points] = graph(&spec, self.hearing_rate());
        self.hearing.outcome = Some(Outcome {
            hint: worth_a_look(&at[0], &at[1], &profile).map(|look| match look {
                Look::SidesDiffer => HearingHint::SidesDiffer,
                Look::LargeLoss => HearingHint::LargeLoss,
            }),
            at,
            spec,
            curves,
            points,
        });
        self.hearing.stage = HearingStage::Result;
        self.hearing_preview()
    }

    /// Back to the volume, everything answered dropped.
    fn start_again(&mut self, said: Option<Said>) -> Vec<Command> {
        let commands = self.stop_sound();
        self.message = None;
        self.hearing = State {
            stage: HearingStage::Prepare,
            listener: self.hearing.listener,
            rests: self.hearing.rests,
            said,
            ..State::default()
        };
        commands
    }

    /// Every tick while the page is open, with the probe's report, after the window took it in.
    pub(super) fn hearing_tick(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        if !self.hearing.under_way() {
            return Vec::new();
        }
        if let Some(was) = self.hearing.conditions {
            let is = self.hearing_conditions();
            if is.muted != was.muted {
                return self.start_again(Some(Said::VolumeChanged));
            }
            // The effect says its rate only while something plays, and 48 kHz stands in for it
            // until then: a rate that leaves out less than before is no news, and one that leaves
            // out more is only the truth of the first tone. That one is the same at every rate.
            let fewer = (was.fits.iter().zip(&is.fits)).any(|(was, is)| *was && !is);
            if is.mode != was.mode || (fewer && self.hearing.answered) {
                return self.start_again(Some(Said::OutputChanged));
            }
            if fewer {
                self.hearing.conditions = Some(is);
                self.hearing.test = EarTest::new(is.fits, self.random);
            }
        }
        if self.hearing.stage != HearingStage::Asking {
            return Vec::new();
        }
        if self.no_tones().is_some() {
            let mut commands = self.stop_sound();
            commands.extend(self.hearing_stopped());
            return commands;
        }
        if let Some(asked) = self.hearing.asked {
            let over = (self.sent).is_some_and(|sent| sent.generation == asked && sent.over);
            if !over {
                return Vec::new();
            }
            self.hearing.asked = None;
            if report.generation != asked || report.phase != ProbePhase::Ended {
                // Not played, or not to its end: no answer to it would mean anything. Why is the
                // window's message already.
                return self.hearing_stopped();
            }
            // In front of the lane's volume a tone is no louder than the slider, and a threshold
            // found there would be the slider's. The effect says so of every tone: it cannot tell.
            if report.slider_limits && self.context.mode != Some(Entry::Apo) {
                return self.start_again(Some(Said::TurnUp));
            }
            self.hearing.answerable = true;
        } else if self.hearing.next_at.is_some_and(|at| now >= at) {
            return self.play_tone(now);
        }
        Vec::new()
    }

    /// The volumes the tone asked for last is heard through ([`crossfx_core::messages::AudioToUi`]'s
    /// `ToneVolume`).
    pub(crate) fn tone_volume(&mut self, volume: &ProbeVolume) -> Vec<Command> {
        if self.page != OcPage::Hearing || !self.hearing.under_way() {
            return Vec::new();
        }
        match &self.hearing.volume {
            Some(was) if !was.is_same(volume) => self.start_again(Some(Said::VolumeChanged)),
            Some(_) => Vec::new(),
            None => {
                self.hearing.volume = Some(volume.clone());
                Vec::new()
            }
        }
    }

    /// The page's sound was stopped with the page still open — Stop, Escape, the window hidden, the
    /// power or the sound mode changed. The stop itself is asked for already: the check waits for
    /// "Continue", and "Hold to compare" is let go.
    pub(super) fn hearing_stopped(&mut self) -> Vec<Command> {
        if self.hearing.stage == HearingStage::Asking {
            self.hearing.stage = HearingStage::Paused;
            self.hearing.asked = None;
            self.hearing.next_at = None;
            self.hearing.answerable = false;
        }
        if std::mem::take(&mut self.hearing.comparing) {
            return self.hearing_preview();
        }
        Vec::new()
    }

    // ---- the result -------------------------------------------------------------------------

    /// The device's entry, or a new one, with what the check found.
    fn hearing_entry(&self) -> Option<OutputCalibration> {
        let outcome = self.hearing.outcome.as_ref()?;
        let mut entry = self
            .saved
            .clone()
            .unwrap_or_else(|| fresh_draft(&self.device, &self.port, None, &self.context.name));
        put_gains(&mut entry, &outcome.spec);
        entry.hearing_on = !outcome.spec.is_neutral();
        let [left, right] = outcome.at.map(|ear| ear.saved().to_vec());
        entry.hearing_left_at = left;
        entry.hearing_right_at = right;
        put_path(&mut entry);
        entry.hearing_both = self.hearing.ear == HearingEar::Both;
        Some(entry)
    }

    fn hearing_preview(&self) -> Vec<Command> {
        match self.hearing_entry() {
            Some(entry) if self.hearing.comparing => vec![Command::Compared(
                entry,
                Compare {
                    hearing: true,
                    ..Compare::default()
                },
            )],
            Some(entry) => vec![Command::Preview(Some(entry))],
            None => Vec::new(),
        }
    }

    /// Off the page: what is not saved is dropped, and what is saved plays again.
    fn leave_hearing(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Start, commands);
        // "Louder" on the channel check's pages plays the last sound again: never a tone.
        self.sent = None;
        self.slider_limits = false;
        self.hearing = State {
            rests: self.hearing.rests,
            ..State::default()
        };
        commands.push(Command::Preview(None));
    }

    fn save_hearing(&mut self, commands: &mut Vec<Command>) {
        let Some(mut entry) = self.hearing_entry().filter(|entry| entry.hearing_on) else {
            return;
        };
        if self.saved.is_none() && self.others().len() >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return;
        }
        if entry.name.is_empty() {
            self.context.name.clone_into(&mut entry.name);
        }
        self.hearing.rests = false;
        commands.extend(self.store(entry));
        self.leave_hearing(commands);
    }

    fn remove_hearing(&mut self, commands: &mut Vec<Command>) {
        if let Some(mut entry) = self.saved.clone() {
            copy_check(&OutputCalibration::default(), &mut entry);
            self.hearing.rests = false;
            if entry.is_empty() {
                copy_check(&entry, &mut self.draft);
                self.saved = None;
                commands.push(Command::Remove(self.device.clone(), self.port.clone()));
            } else {
                commands.extend(self.store(entry));
            }
        }
        self.leave_hearing(commands);
    }

    /// The start page's switch. A check the other corrections leave nothing to do stays off, and
    /// comes on by itself once they do.
    fn switch_hearing(&mut self, on: bool) -> Vec<Command> {
        let Some(mut entry) = self.saved.clone() else {
            return Vec::new();
        };
        self.hearing.rests = on && plays_nothing(&entry);
        entry.hearing_on = on && !self.hearing.rests;
        self.store(entry)
    }

    /// `entry` is about to be saved in place of what is: its gains follow the profile and the
    /// full-range response, and the channel check's draft, which is saved whole, keeps the same.
    pub(super) fn hearing_follows(&mut self, entry: &mut OutputCalibration) {
        self.hearing.rests = self.fit_hearing(entry);
        copy_check(entry, &mut self.draft);
        // And what of the entry could not be read, a side of the check among it, which goes with
        // its ear as the numbers do.
        self.draft.extra.clone_from(&entry.extra);
    }

    /// `entry` as a preview plays it: with the check as saving it would leave it. Not for saving
    /// itself, which has to see who switched the check off.
    pub(super) fn as_saved(&self, mut entry: OutputCalibration) -> OutputCalibration {
        self.fit_hearing(&mut entry);
        entry
    }

    /// Fit the check of `entry` to its other corrections, and switch it on again if only they kept
    /// it off; whether they keep it off now.
    ///
    /// The numbers `entry` comes with are for the sides of what is saved: whoever changes the front
    /// pair starts from the saved entry, or from the draft, which has the saved check. So they are
    /// exchanged here, against what is saved, and nowhere else: [`refit_hearing`] runs twice for
    /// one save and would exchange them back.
    fn fit_hearing(&self, entry: &mut OutputCalibration) -> bool {
        let Some(was) = &self.saved else {
            return false;
        };
        let on = entry.hearing_on;
        if swaps_sides(was) != swaps_sides(entry) {
            entry.exchange_hearing_sides();
        }
        refit_hearing(was, entry);
        if on && !entry.hearing_on {
            return true;
        }
        if self.hearing.rests && !plays_nothing(entry) {
            entry.hearing_on = is_saved(entry);
            return false;
        }
        self.hearing.rests
    }

    // ---- the view ---------------------------------------------------------------------------

    /// What the page says over its buttons: its own word, the window's, or why no tone can play.
    pub(super) fn hearing_message(&self) -> Option<String> {
        let said = self.hearing.said.map(|said| {
            tr(match said {
                Said::VolumeChanged => VOLUME_CHANGED,
                Said::OutputChanged => OUTPUT_CHANGED,
                Said::TurnUp => TURN_UP,
                Said::HeardSilence => HEARD_SILENCE,
                Said::Disagree => ANSWERS_DISAGREE,
                // Only behind the effect is the volume the user has at hand behind the tones too.
                Said::NothingHeard if self.context.mode == Some(Entry::Apo) => NO_SOUND_HEARD,
                Said::NothingHeard => NO_SOUND_HEARD_HERE,
            })
        });
        said.or_else(|| self.message.map(super::message_text))
            .or_else(|| self.no_tones())
    }

    /// What the start page says of a check the other corrections leave nothing to do.
    pub(super) fn hearing_rests(&self) -> Option<String> {
        (self.page == OcPage::Start && self.hearing.rests).then(|| tr(NOTHING_LEFT))
    }

    pub(super) fn hearing_view(&self) -> HearingView {
        let state = &self.hearing;
        let product = (self.context.processed_by.as_ref())
            .filter(|product| !product.is_empty() && !self.context.leveller);
        let mut view = HearingView {
            stage: state.stage,
            listener: state.listener,
            suggested: suggested(&self.context.form_factor),
            can_play: self.no_tones().is_none(),
            note: product.map(|product| tr_args(PROCESSED_BY, &[product])),
            saved: self.saved.as_ref().is_some_and(is_saved),
            ear: state.ear,
            progress: state.test.as_ref().map_or(0.0, EarTest::progress),
            answerable: state.answerable,
            can_skip: self.can_skip_ear(),
            no_profile: state.ear != HearingEar::Both
                && !(self.saved.as_ref())
                    .is_some_and(|entry| matches!(entry.profile_spec(), Ok(Some(_)))),
            comparing: state.comparing,
            ..HearingView::default()
        };
        if let Some(outcome) = &state.outcome {
            view.curves.clone_from(&outcome.curves);
            view.points.clone_from(&outcome.points);
            view.even = outcome.spec.is_neutral();
            view.hint = outcome.hint;
        }
        view
    }

    /// The start page's switch, for a check that is saved.
    pub(super) fn hearing_switch(&self) -> Option<bool> {
        let entry = self.saved.as_ref()?;
        is_saved(entry).then_some(entry.hearing_on)
    }
}

/// What the filters for `spec` do at `rate` — not what was asked of them, which a narrow raise does
/// not come out as — left and right: the curve, and the check's own frequencies.
fn graph(spec: &HearingSpec, rate: f64) -> [[Vec<(f32, f32)>; 2]; 2] {
    const POINTS: usize = 120;
    let (low, high) = (250.0_f64, 16_000.0_f64.min(0.45 * rate));
    let designed = SideDesigned::hearing(spec, rate);
    let response = |hz: f64| {
        designed.as_ref().map_or([0.0; 2], |designed| {
            designed.response_db(hz).map(|db| db - designed.preamp_db)
        })
    };
    let sides = |frequencies: Vec<f64>| {
        [0, 1].map(|side| {
            (frequencies.iter())
                .map(|&hz| (hz as f32, response(hz)[side] as f32))
                .collect()
        })
    };
    let curve = (0..POINTS)
        .map(|point| low * (high / low).powf(point as f64 / (POINTS - 1) as f64))
        .collect();
    let bands = (HEARING_HZ.into_iter().map(f64::from))
        .filter(|hz| *hz <= high)
        .collect();
    [sides(curve), sides(bands)]
}

fn profile_of(entry: &OutputCalibration) -> [f32; HEARING_BANDS] {
    profile_db(entry.profile_spec().ok().flatten().as_ref())
}

fn put_gains(entry: &mut OutputCalibration, spec: &HearingSpec) {
    entry.hearing_left_db = spec.left_db.to_vec();
    entry.hearing_right_db = spec.right_db.to_vec();
}

/// What the full-range response of `entry` does to the left and the right side at the check's
/// frequencies, dB: to its tones as to music.
fn path_of(entry: &OutputCalibration) -> [[f32; HEARING_BANDS]; 2] {
    let (response, swapped) = response_of(entry).unzip();
    let mut path = response_db(response.as_ref());
    if swapped == Some(true) {
        path.swap(0, 1);
    }
    path
}

/// Whether what `entry` plays has the front pair swapped: its channels then sound on the other
/// side than they would without.
fn swaps_sides(entry: &OutputCalibration) -> bool {
    let speakers = entry.speaker_spec().ok().flatten();
    speakers.is_some_and(|speakers| speakers.swap_front)
}

/// The full-range response `entry` plays, and whether each side goes through the other speaker's:
/// the front pair is swapped before it.
fn response_of(entry: &OutputCalibration) -> Option<(ResponseSpec, bool)> {
    Some((entry.response_spec().ok().flatten()?, swaps_sides(entry)))
}

/// Keep with a check just made what the response of `entry` did to its tones; nothing for none.
fn put_path(entry: &mut OutputCalibration) {
    let path = path_of(entry);
    let changes = path.as_flattened().iter().any(|db| *db != 0.0);
    let [left, right] = path.map(|side| if changes { side.to_vec() } else { Vec::new() });
    entry.hearing_left_path_db = left;
    entry.hearing_right_path_db = right;
}

/// Work the gains of `entry` out again from its thresholds when its headphone profile or its
/// full-range response is not that of `was`: music passes through the profile and the check's tones
/// did not, and the response they passed through was that of its day, so what one leaves to raise
/// the other does not. Always from what the check found, never from the gains there are, so doing it
/// again changes nothing. Gains without a whole set of thresholds stay as they are. A check left
/// with nothing to do is switched off, so that its switch does not say it plays.
pub(crate) fn refit_hearing(was: &OutputCalibration, entry: &mut OutputCalibration) {
    let profile = |entry: &OutputCalibration| entry.profile_spec().ok().flatten();
    if profile(was) == profile(entry) && response_of(was) == response_of(entry) {
        return;
    }
    let (Some(at), Some(then)) = (entry.hearing_thresholds(), entry.hearing_path()) else {
        return;
    };
    let (profile, now) = (profile_of(entry), path_of(entry));
    let music = [0, 1].map(|side| {
        std::array::from_fn(|band| profile[band] + (now[side][band] - then[side][band]))
    });
    let spec = gains(&at, &music);
    put_gains(entry, &spec);
    entry.hearing_on &= !spec.is_neutral();
}

/// `to` with the check of `from`.
fn copy_check(from: &OutputCalibration, to: &mut OutputCalibration) {
    to.hearing_on = from.hearing_on;
    to.hearing_both = from.hearing_both;
    to.hearing_left_db.clone_from(&from.hearing_left_db);
    to.hearing_right_db.clone_from(&from.hearing_right_db);
    to.hearing_left_at.clone_from(&from.hearing_left_at);
    to.hearing_right_at.clone_from(&from.hearing_right_at);
    (to.hearing_left_path_db).clone_from(&from.hearing_left_path_db);
    (to.hearing_right_path_db).clone_from(&from.hearing_right_path_db);
}

/// The check of `entry` is saved whole, and its gains are all 0.
fn plays_nothing(entry: &OutputCalibration) -> bool {
    is_saved(entry)
        && (entry.hearing_left_db.iter().chain(&entry.hearing_right_db)).all(|gain| *gain == 0.0)
}

fn is_saved(entry: &OutputCalibration) -> bool {
    !entry.hearing_left_db.is_empty() || !entry.hearing_right_db.is_empty()
}

/// What plays of it, in the window's words. Never a number: what somebody hears is their own.
///
/// Asked of the spec the lane plays, not of the switch: gains that are all 0, or damaged ones, are
/// saved and switched on and still play nothing.
pub(super) fn summary(entry: &OutputCalibration) -> Option<String> {
    let spec = entry.hearing_spec().ok().flatten();
    spec.map(|_| tr(HEARING_CHECK))
}

#[cfg(test)]
mod tests;
