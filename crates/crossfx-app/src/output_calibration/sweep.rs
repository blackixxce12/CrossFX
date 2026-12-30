//! The window's side of the sweep (1.3.5): a soft tone glides through the treble, the user holds a
//! key where it jumps out or sinks away, and every such place becomes a mark to look at closely, to
//! change by ear and to save as one narrow filter. What a press means is `crossfx_dsp::tuning`'s.
//!
//! **Where the tone is** nobody tells the window: it is worked out from the moment the lane says
//! that it plays, by the same arithmetic the lane glides by ([`sweep_hz`]). A press is timed on the
//! same clock.
//!
//! **Always through what is found.** The tone passes the profile and the tuning as they are
//! previewed, so another pass shows what is left, and a mark changed while its place goes round is
//! heard at once, with no new sound. During a pass nothing changes: its marks play once it is over.
//!
//! **What was saved before** is taken up again as marks, played as it was saved until the first
//! change: a second session refines it, and a mark may lie on top of another.
//!
//! **How loud** is the probe's to say, in the headphones' row whoever was named elsewhere in the
//! window. The first pass after the page is opened is always the quietest; only "Louder" raises it,
//! and what it reached stays until the page is left.

use std::time::Instant;

use crossfx_core::calibration::{
    Compare, FilterKind, MOST_SWEEP_FILTERS, OutputCalibration, ProbePhase, ProbeReport,
    ProbeSound, ProfileFilter, SweepSound,
};
use crossfx_core::i18n::tr;
use crossfx_dsp::probe::{MUSIC_OUT_SECONDS, SILENCE_SECONDS, sweep_hz, sweep_seconds};
use crossfx_dsp::tuning::sweep::{filters, once};
use crossfx_dsp::tuning::{Heard, Mark, Refusal};
use crossfx_ui::dialogs::output_calibration::sweep::{SWEEP_DIPS, SWEEP_EDGE};
use crossfx_ui::dialogs::output_calibration::{
    Listener, OcPage, SweepAction, SweepHeard, SweepMark, SweepStage, SweepView,
};

use super::by_ear::{Part, curve, scaled, share_beside};
use super::{Command, Wizard, suggested};

/// How much of the marks is used unless the user says otherwise: what one hears of a pure tone is
/// not all wrong in music.
const STRENGTH: f64 = 0.7;
/// The deepest cut and the highest boost a mark can have, dB: what a saved filter is one of.
const MARK_DB: (f64, f64) = (-9.0, 3.0);
/// How much of the round has to be left on either side of a mark that moved in it, octaves.
const ROOM_OCT: f64 = 1.0 / 12.0;

/// What the page keeps while the window is open.
#[derive(Clone, Default)]
pub(super) struct State {
    stage: SweepStage,
    pub(super) listener: Option<Listener>,
    noise: bool,
    falls: bool,
    marks: Vec<Mark>,
    /// How many of them there were before the pass that plays, or played last.
    before: usize,
    picked: usize,
    strength: f64,
    /// Something differs from what was saved when the page opened, which plays as it is until then.
    changed: bool,
    /// The pass that plays, and when its sound began.
    pass: Option<SweepSound>,
    began: Option<Instant>,
    /// Where in it the clock stood last, seconds; `None` before its first sound.
    at: Option<f64>,
    held: Option<(SweepHeard, f64)>,
    comparing: bool,
    curve: Vec<(f32, f32)>,
}

/// Without the marks: they say what this person hears.
impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sweep")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl State {
    /// The marks that may play: one refused is shown and nothing more.
    fn usable(&self, top_hz: f64) -> Vec<Mark> {
        (self.marks.iter().copied())
            .filter(|mark| mark.refusal(top_hz).is_none())
            .collect()
    }
}

impl Wizard {
    /// The way there from the start page and its switch, and what the page's controls ask for.
    pub(super) fn sweep_act(&mut self, action: SweepAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if let SweepAction::On(on) = action {
            return self.switch_part(Part::Sweep, on);
        }
        if action == SweepAction::Open {
            if self.page == OcPage::Start && self.tuning_offered() {
                self.open_sweep(&mut commands);
            }
            return commands;
        }
        if self.page != OcPage::Sweep {
            return commands;
        }
        self.sweep_clock(now);
        let can_play = self.no_tuning().is_none();
        match (action, self.sweep.stage) {
            (SweepAction::Back, SweepStage::Review) => {
                commands.extend(self.stop_sound());
                self.message = None;
                self.sweep.stage = SweepStage::Intro;
            }
            (SweepAction::Back, _) => self.leave_sweep(&mut commands),
            (SweepAction::Listen(listener), SweepStage::Intro) => {
                self.sweep.listener = Some(listener);
            }
            (SweepAction::Noise(noise), SweepStage::Intro) => self.sweep.noise = noise,
            (SweepAction::Start, SweepStage::Intro) => {
                if can_play && self.sweep.listener == Some(Listener::Headphones) {
                    self.sweep.falls = false;
                    commands.extend(self.new_pass(now));
                }
            }
            (SweepAction::Again, SweepStage::Review | SweepStage::Result) if can_play => {
                self.sweep.falls = !self.sweep.falls;
                commands.extend(self.new_pass(now));
            }
            (SweepAction::Louder, SweepStage::Playing) if self.sweep_can_louder() => {
                // What this pass has found so far is heard through in the next one, as everything
                // found is, and belongs to the same review.
                self.release_mark();
                self.step += 1;
                commands.extend(self.play_pass(now));
            }
            (SweepAction::Louder, SweepStage::Review) if self.sweep_can_louder() => {
                self.step += 1;
                commands.extend(self.go_round(now));
            }
            (SweepAction::Press(heard), SweepStage::Playing) => {
                if self.is_live()
                    && self.sweep.held.is_none()
                    && self.sweep.marks.len() < MOST_SWEEP_FILTERS
                {
                    self.sweep.held = self.sweep.at.map(|at| (heard, at));
                }
            }
            (SweepAction::Release, SweepStage::Playing) => self.release_mark(),
            (SweepAction::Pick(index), SweepStage::Review) => {
                if index < self.sweep.marks.len() && index != self.sweep.picked {
                    commands.extend(self.pick_mark(index, now));
                }
            }
            (SweepAction::NextMark, SweepStage::Review) => {
                if self.sweep.picked + 1 < self.sweep.marks.len() {
                    commands.extend(self.pick_mark(self.sweep.picked + 1, now));
                } else {
                    commands.extend(self.stop_sound());
                    self.message = None;
                    self.sweep.stage = SweepStage::Result;
                }
            }
            (
                SweepAction::Stronger
                | SweepAction::Weaker
                | SweepAction::Lower
                | SweepAction::Higher
                | SweepAction::Wider
                | SweepAction::Narrower,
                SweepStage::Review,
            ) => commands.extend(self.change_mark(action, now)),
            (SweepAction::Drop, SweepStage::Review) => commands.extend(self.drop_mark(now)),
            (SweepAction::Loop(true), SweepStage::Review) if can_play && !self.is_live() => {
                commands.extend(self.go_round(now));
            }
            (SweepAction::Loop(false), SweepStage::Review) => commands.extend(self.stop_sound()),
            (SweepAction::Strength(strength), SweepStage::Result) if strength.is_finite() => {
                let strength = f64::from(strength.clamp(0.0, 1.0));
                if strength != self.sweep.strength {
                    self.sweep.strength = strength;
                    self.sweep.changed = true;
                    commands.extend(self.sweep_preview());
                }
            }
            (SweepAction::Compare(held), SweepStage::Result) => {
                if held != self.sweep.comparing {
                    self.sweep.comparing = held;
                    commands.extend(self.sweep_preview());
                }
            }
            (SweepAction::Save, SweepStage::Result) => self.save_sweep(&mut commands),
            (SweepAction::Remove, SweepStage::Intro | SweepStage::Result) => {
                self.remove_part(Part::Sweep, &mut commands);
                self.leave_sweep(&mut commands);
            }
            _ => {}
        }
        commands
    }

    fn open_sweep(&mut self, commands: &mut Vec<Command>) {
        let saved = (self.saved.as_ref()).map_or_else(Vec::new, |entry| Part::Sweep.filters(entry));
        let strength = strength_of(&saved);
        self.sweep = State {
            listener: self.tuning_listener(),
            marks: (saved.iter())
                .filter_map(|filter| mark_of(filter, strength))
                .collect(),
            strength,
            ..State::default()
        };
        self.go(OcPage::Sweep, commands);
        // Quietly again, whatever was reached before; and the channel check's last sound is not
        // this page's to make louder.
        self.step = 0;
        self.sent = None;
        self.slider_limits = false;
        commands.extend(self.sweep_preview());
    }

    /// Off the page: what is not saved is dropped, and what is saved plays again.
    fn leave_sweep(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Start, commands);
        self.step = 0;
        self.sent = None;
        self.slider_limits = false;
        self.tuning_rests = false;
        self.sweep = State {
            listener: self.sweep.listener,
            ..State::default()
        };
        commands.push(Command::Preview(None));
    }

    fn save_sweep(&mut self, commands: &mut Vec<Command>) {
        let filters = self.sweep_filters();
        if filters.is_empty() {
            // A strength of nothing is nothing to keep; without a mark there is no Save at all.
            if !self.sweep.usable(self.sweep_top()).is_empty() {
                self.remove_part(Part::Sweep, commands);
                self.leave_sweep(commands);
            }
        } else if self.save_part(Part::Sweep, &filters, commands) {
            self.leave_sweep(commands);
        }
    }

    // ---- the passes -------------------------------------------------------------------------

    /// The top of a whole pass at the output's rate, Hz.
    fn sweep_top(&self) -> f64 {
        SweepSound::hz(f64::from(once(self.hearing_rate(), false, false).high))
    }

    /// "Louder" has something to make louder.
    fn sweep_can_louder(&self) -> bool {
        self.is_live() && self.can_louder()
    }

    fn new_pass(&mut self, now: Instant) -> Vec<Command> {
        self.sweep.before = self.sweep.marks.len();
        self.play_pass(now)
    }

    /// Play the sweep from its beginning, through everything found so far.
    fn play_pass(&mut self, now: Instant) -> Vec<Command> {
        let sound = once(self.hearing_rate(), self.sweep.falls, self.sweep.noise);
        let found = self.sweep.marks.len() > self.sweep.before;
        self.sweep.changed |= found;
        let compared = std::mem::take(&mut self.sweep.comparing);
        let mut commands = Vec::new();
        if found || compared || self.tuning_rests {
            commands.extend(self.sweep_preview());
        }
        self.message = None;
        self.sweep.stage = SweepStage::Playing;
        self.sweep.pass = Some(sound);
        self.sweep.began = None;
        self.sweep.at = None;
        self.sweep.held = None;
        commands.extend(self.play(ProbeSound::Sweep(sound), now));
        commands
    }

    /// Where the pass stands at `now`: never past its end.
    fn sweep_clock(&mut self, now: Instant) {
        if let (Some(pass), Some(began)) = (&self.sweep.pass, self.sweep.began)
            && let Some(since) = now.checked_duration_since(began)
        {
            let lead = MUSIC_OUT_SECONDS + SILENCE_SECONDS;
            let at = since.as_secs_f64() - lead;
            self.sweep.at = (at >= 0.0).then(|| at.min(sweep_seconds(pass)));
        }
    }

    /// The key is up, or has to count as such: its mark is made.
    fn release_mark(&mut self) {
        let state = &mut self.sweep;
        let (Some((heard, pressed)), Some(pass)) = (state.held.take(), &state.pass) else {
            return;
        };
        let released = state.at.unwrap_or(pressed);
        let heard = match heard {
            SweepHeard::Louder => Heard::Louder,
            SweepHeard::Quieter => Heard::Quieter,
        };
        state
            .marks
            .push(Mark::caught(pass, pressed, released, heard));
    }

    /// The pass is over, however it ended: on to what it found, or to what there was before.
    fn end_pass(&mut self) -> Vec<Command> {
        self.release_mark();
        let state = &mut self.sweep;
        state.pass = None;
        state.began = None;
        state.at = None;
        if state.marks.len() > state.before {
            state.picked = state.before;
            state.stage = SweepStage::Review;
            state.changed = true;
            return self.sweep_preview();
        }
        state.picked = 0;
        state.stage = if state.marks.is_empty() {
            SweepStage::Intro
        } else {
            SweepStage::Result
        };
        Vec::new()
    }

    /// Every tick while the page is open, after the window took the probe's report in.
    pub(super) fn sweep_tick(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if self.sweep.stage == SweepStage::Playing
            && self.sweep.began.is_none()
            && report.phase == ProbePhase::Playing
            && self
                .sent
                .is_some_and(|sent| sent.generation == report.generation)
        {
            self.sweep.began = Some(now);
        }
        self.sweep_clock(now);
        if self.no_tuning().is_some() {
            commands.extend(self.stop_sound());
        }
        if self.sweep.stage == SweepStage::Playing && !self.is_live() {
            commands.extend(self.end_pass());
        }
        commands
    }

    /// The page's sound was stopped with the page still open: a pass ends there with what it has
    /// found, and "Hold to compare" is let go.
    pub(super) fn sweep_stopped(&mut self) -> Vec<Command> {
        if self.sweep.stage == SweepStage::Playing {
            return self.end_pass();
        }
        if std::mem::take(&mut self.sweep.comparing) {
            return self.sweep_preview();
        }
        Vec::new()
    }

    // ---- the marks --------------------------------------------------------------------------

    /// Play the picked mark's place round and round.
    fn go_round(&mut self, now: Instant) -> Vec<Command> {
        let Some(mark) = self.sweep.marks.get(self.sweep.picked) else {
            return self.stop_sound();
        };
        let round = mark.around(self.sweep.noise, self.sweep_top());
        self.message = None;
        self.play(ProbeSound::Sweep(round), now)
    }

    fn pick_mark(&mut self, index: usize, now: Instant) -> Vec<Command> {
        self.sweep.picked = index;
        if self.is_live() {
            self.go_round(now)
        } else {
            Vec::new()
        }
    }

    /// Whether the round that plays still has `mark` in it with some room on either side.
    fn round_holds(&self, mark: &Mark) -> bool {
        let Some(ProbeSound::Sweep(round)) = self.sent.map(|sent| sent.sound) else {
            return false;
        };
        let (low, high) = ends(&round);
        let reach = (0.5 * mark.width_oct + ROOM_OCT).exp2();
        // At either end of what a round can be there is no room to be had.
        let fresh = mark.around(self.sweep.noise, self.sweep_top());
        (low * reach <= mark.hz || round.low <= fresh.low)
            && (mark.hz * reach <= high || round.high >= fresh.high)
    }

    fn change_mark(&mut self, action: SweepAction, now: Instant) -> Vec<Command> {
        let Some(mark) = self.sweep.marks.get_mut(self.sweep.picked) else {
            return Vec::new();
        };
        let changed = match action {
            SweepAction::Stronger => mark.stronger(),
            SweepAction::Weaker => mark.weaker(),
            SweepAction::Lower => mark.lower(),
            SweepAction::Higher => mark.higher(),
            SweepAction::Wider => mark.wider(),
            SweepAction::Narrower => mark.narrower(),
            _ => return Vec::new(),
        };
        if *mark == changed {
            return Vec::new();
        }
        *mark = changed;
        self.sweep.changed = true;
        let mut commands = self.sweep_preview();
        if self.is_live() && !self.round_holds(&changed) {
            commands.extend(self.go_round(now));
        }
        commands
    }

    fn drop_mark(&mut self, now: Instant) -> Vec<Command> {
        if self.sweep.picked >= self.sweep.marks.len() {
            return Vec::new();
        }
        self.sweep.marks.remove(self.sweep.picked);
        self.sweep.picked = (self.sweep.picked).min(self.sweep.marks.len().saturating_sub(1));
        self.sweep.changed = true;
        let mut commands = self.sweep_preview();
        if self.is_live() {
            commands.extend(self.go_round(now));
        }
        commands
    }

    // ---- what plays -------------------------------------------------------------------------

    /// The filters of what is found, as they are heard and saved: beside the tonal balance, which
    /// stays as it is.
    fn sweep_filters(&self) -> Vec<ProfileFilter> {
        if !self.sweep.changed {
            // To the last digit what was saved.
            return (self.saved.as_ref()).map_or_else(Vec::new, |entry| Part::Sweep.filters(entry));
        }
        let found = filters(&self.sweep.usable(self.sweep_top()), self.sweep.strength);
        let share = share_beside(&self.beside(Part::Sweep), &found);
        scaled(found, share)
    }

    fn sweep_entry(&self, filters: &[ProfileFilter]) -> OutputCalibration {
        let mut entry = self.tuning_base();
        Part::Sweep.put(&mut entry, filters);
        entry
    }

    /// Have the lane play what the page stands at, the saved tonal balance beside it.
    pub(super) fn sweep_preview(&mut self) -> Vec<Command> {
        self.tuning_rests = false;
        let filters = self.sweep_filters();
        self.sweep.curve = curve(&filters);
        let entry = self.sweep_entry(&filters);
        let as_saved = (self.saved.as_ref()).map_or(filters.is_empty(), |saved| *saved == entry);
        if self.sweep.comparing {
            let compare = Compare {
                tuning: true,
                ..Compare::default()
            };
            vec![Command::Compared(entry, compare)]
        } else if as_saved {
            vec![Command::Preview(None)]
        } else {
            vec![Command::Preview(Some(entry))]
        }
    }

    // ---- the view ---------------------------------------------------------------------------

    pub(super) fn sweep_view(&self) -> SweepView {
        let state = &self.sweep;
        let top = self.sweep_top();
        let whole = (state.pass).unwrap_or_else(|| once(self.hearing_rate(), false, state.noise));
        let (low, high) = ends(&whole);
        SweepView {
            stage: state.stage,
            listener: state.listener,
            suggested: suggested(&self.context.form_factor),
            can_play: self.no_tuning().is_none(),
            note: self.tuning_note(),
            saved: (self.saved.as_ref()).is_some_and(|entry| Part::Sweep.is_saved(entry)),
            noise: state.noise,
            playing: self.is_live(),
            can_louder: self.sweep_can_louder(),
            at_hz: (state.pass.as_ref())
                .zip(state.at)
                .map(|(pass, at)| sweep_hz(pass, at) as f32),
            range_hz: (low as f32, high as f32),
            pressed: state.held.map(|(heard, _)| heard),
            marks: (state.marks.iter())
                .map(|mark| SweepMark {
                    hz: mark.hz as f32,
                    db: mark.db as f32,
                    width_oct: mark.width_oct as f32,
                    refused: mark.refusal(top).map(|refusal| {
                        tr(match refusal {
                            Refusal::Null => SWEEP_DIPS,
                            Refusal::Edge => SWEEP_EDGE,
                        })
                    }),
                })
                .collect(),
            full: state.marks.len() >= MOST_SWEEP_FILTERS,
            picked: state.picked,
            strength: state.strength as f32,
            curve: state.curve.clone(),
            comparing: state.comparing,
        }
    }
}

/// The lowest and the highest frequency of `sweep`, Hz.
fn ends(sweep: &SweepSound) -> (f64, f64) {
    (
        SweepSound::hz(f64::from(sweep.low)),
        SweepSound::hz(f64::from(sweep.high)),
    )
}

/// The strength saved filters are taken up again with: the usual one, or as much more as it takes
/// for every one of them to be a mark within its limits.
fn strength_of(saved: &[ProfileFilter]) -> f64 {
    (saved.iter())
        .map(|filter| {
            let gain = f64::from(filter.gain_db);
            gain / if gain < 0.0 { MARK_DB.0 } else { MARK_DB.1 }
        })
        .fold(STRENGTH, f64::max)
        .min(1.0)
}

/// The mark a saved filter was made from, at `strength`: [`Mark::filter`] backwards. `None` for one
/// no mark makes, written into the file by hand.
fn mark_of(filter: &ProfileFilter, strength: f64) -> Option<Mark> {
    if filter.kind != FilterKind::Peak || filter.gain_db == 0.0 {
        return None;
    }
    let mut mark = Mark {
        hz: f64::from(filter.fc),
        width_oct: 1.0,
        db: f64::from(filter.gain_db) / strength,
    };
    // How wide a filter comes out for a mark is that file's to know, and only ever narrower for a
    // narrower mark: found by halves.
    let (mut narrow, mut wide) = (0.125, 1.0);
    for _ in 0..24 {
        mark.width_oct = 0.5 * (narrow + wide);
        if mark.filter().q > filter.q {
            narrow = mark.width_oct;
        } else {
            wide = mark.width_oct;
        }
    }
    Some(mark)
}

#[cfg(test)]
mod tests;
