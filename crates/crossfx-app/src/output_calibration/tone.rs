//! The window's side of the tonal balance (1.3.5): the user's own music plays, a slider goes between
//! two sounds, and the answers become a few broad filters. What is asked and what an answer means is
//! `crossfx_dsp::tuning`'s.
//!
//! **Every place of a slider is equally loud**, or the louder one would be taken for the better one.
//! How loud a curve is depends on the music, so the window listens to the output lane's ten bars
//! ([`Wizard::listen`]) with what the tuning itself does taken off, and freezes what it knows for
//! one question ([`Level`]). Without music yet it is pink noise, until there is enough to go by or
//! the slider is moved, whichever comes first.
//!
//! The engine knows pink noise alone, and would let the place that is louder on it rise from below.
//! So a preview says how loud it is on the music ([`OutputCalibration::tuning_loudness_db`]): one
//! number for every place of a slider, and on the result page the one "Hold to compare" rests at.
//! The first question, and the one at which the music becomes known, are no louder on it than what
//! played before them. The others are not held to that, or the level would creep down.
//!
//! **From nothing.** A new session replaces the saved balance: while it asks, the saved one does not
//! play. The saved sweep does, under every place of the slider alike. On the result page the balance
//! plays as saving it would leave it, and "Hold to compare" plays at its loudness on the music.
//!
//! The answers say what one person likes. They live here while the window is open.

use std::time::Instant;

use crossfx_core::SpectrumFrame;
use crossfx_core::calibration::{
    Compare, FilterKind, OutputCalibration, ProfileFilter, ProfileSpec, TUNING_LOUDNESS_DB,
};
use crossfx_dsp::correction;
use crossfx_dsp::tuning::{Balance, Loudness, Music, Region};
use crossfx_ui::dialogs::output_calibration::{
    Listener, OcPage, ToneAction, ToneRegion, ToneStage, ToneView,
};

use super::by_ear::{Part, curve, scaled, share_beside};
use super::{Command, Wizard, suggested};

/// Does nothing that can be heard: a tuning without any filter has no preamp either, and the middle
/// of a slider has to be turned down as its ends are.
const NEXT_TO_NOTHING: ProfileFilter = ProfileFilter {
    kind: FilterKind::Peak,
    fc: 1000.0,
    gain_db: 0.01,
    q: 1.0,
};

/// How loud one question plays, the same at every place of its slider, or the result.
#[derive(Clone)]
struct Level {
    loudness: Loudness,
    db: f64,
    /// It is the music's; otherwise pink noise's, for want of music.
    known: bool,
    /// How much of the balance fits beside the sweep, over the whole slider.
    share: f64,
}

impl Level {
    /// It as a preview states it, unless it cannot be a loudness.
    fn stated(&self) -> Option<f32> {
        let db = self.db as f32;
        TUNING_LOUDNESS_DB.contains(&db).then_some(db)
    }
}

/// What of the tuning plays now: what the bars have to be cleared of.
#[derive(Clone)]
struct Played {
    spec: ProfileSpec,
    rate: f64,
    design: Option<correction::Design>,
}

impl Played {
    fn new(spec: ProfileSpec, rate: f64) -> Self {
        Self {
            spec,
            rate,
            design: correction::design(&spec, rate).ok(),
        }
    }

    /// How loud it is on what `loudness` heard, dB; one that is refused plays nothing.
    fn loudness_db(&self, loudness: &Loudness) -> f64 {
        (self.design.as_ref()).map_or(0.0, |design| {
            loudness.of(self.spec.filters()) + design.preamp_db
        })
    }
}

/// What the page keeps while the window is open.
#[derive(Clone, Default)]
pub(super) struct State {
    stage: ToneStage,
    pub(super) listener: Option<Listener>,
    balance: Option<Balance>,
    music: Music,
    /// The last look at the bars.
    looked: Option<Instant>,
    played: Option<Played>,
    level: Option<Level>,
    /// Where the slider is, and whether it was moved in this question.
    value: f32,
    touched: bool,
    /// The balance's filters as they are previewed, and the preamp of the question's level.
    filters: Vec<ProfileFilter>,
    preamp_db: f32,
    /// How loud the preview says it is.
    stated_db: Option<f32>,
    comparing: bool,
    curve: Vec<(f32, f32)>,
}

/// Without the answers: they say what this person likes.
impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tone")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl Wizard {
    /// The way there from the start page and its switch, and what the page's controls ask for.
    pub(super) fn tone_act(&mut self, action: ToneAction) -> Vec<Command> {
        let mut commands = Vec::new();
        if let ToneAction::On(on) = action {
            return self.switch_part(Part::Tone, on);
        }
        if action == ToneAction::Open {
            if self.page == OcPage::Start && self.tuning_offered() {
                self.tone = State {
                    listener: self.tuning_listener(),
                    ..State::default()
                };
                self.go(OcPage::Tone, &mut commands);
                commands.push(Command::Preview(None));
            }
            return commands;
        }
        if self.page != OcPage::Tone {
            return commands;
        }
        let can_play = self.no_tuning().is_none();
        match (action, self.tone.stage) {
            (ToneAction::Back, ToneStage::Asking) => {
                self.tone.stage = ToneStage::Intro;
                self.tone.balance = None;
                self.tuning_rests = false;
                commands.push(Command::Preview(None));
            }
            (ToneAction::Back, _) => self.leave_tone(&mut commands),
            (ToneAction::Listen(listener), ToneStage::Intro) => {
                self.tone.listener = Some(listener);
            }
            (ToneAction::Start, ToneStage::Intro) => {
                if can_play && self.tone.listener == Some(Listener::Headphones) {
                    self.coin();
                    self.message = None;
                    self.tone.balance = Some(Balance::new((self.random >> 16) as u32));
                    commands.extend(self.ask());
                }
            }
            (ToneAction::Slide(value), ToneStage::Asking) if can_play && value.is_finite() => {
                let value = value.clamp(-1.0, 1.0);
                if value != self.tone.value {
                    self.tone.value = value;
                    self.tone.touched = true;
                    commands.extend(self.tone_preview());
                }
            }
            (ToneAction::Same, ToneStage::Asking) if can_play => {
                commands.extend(self.answer_tone(None));
            }
            (ToneAction::Choose, ToneStage::Asking) if can_play && self.tone.touched => {
                commands.extend(self.answer_tone(Some(f64::from(self.tone.value))));
            }
            (ToneAction::Undo, ToneStage::Asking | ToneStage::Result) => {
                if (self.tone.balance.as_mut()).is_some_and(Balance::undo) {
                    self.tone.comparing = false;
                    commands.extend(self.ask());
                }
            }
            (ToneAction::Finish, ToneStage::Asking) => {
                if self.tone.balance.as_ref().is_some_and(Balance::can_finish) {
                    commands.extend(self.found_tone());
                }
            }
            (ToneAction::Compare(held), ToneStage::Result) => {
                if held != self.tone.comparing {
                    self.tone.comparing = held;
                    // Music that was not known yet may be by now. Letting go changes nothing.
                    if held && !self.tone.level.as_ref().is_some_and(|level| level.known) {
                        self.freeze_result();
                    }
                    commands.extend(self.tone_preview());
                }
            }
            (ToneAction::Save, ToneStage::Result) => {
                let filters = self.tone.filters.clone();
                if !filters.is_empty() && self.save_part(Part::Tone, &filters, &mut commands) {
                    self.leave_tone(&mut commands);
                }
            }
            (ToneAction::Remove, ToneStage::Intro | ToneStage::Result) => {
                self.remove_part(Part::Tone, &mut commands);
                self.leave_tone(&mut commands);
            }
            _ => {}
        }
        commands
    }

    /// Off the page: what is not saved is dropped, and what is saved plays again.
    fn leave_tone(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Start, commands);
        self.tuning_rests = false;
        self.tone = State {
            listener: self.tone.listener,
            ..State::default()
        };
        commands.push(Command::Preview(None));
    }

    // ---- the questions ----------------------------------------------------------------------

    /// The question the balance stands at, its slider in the middle.
    fn ask(&mut self) -> Vec<Command> {
        self.look_at_what_plays();
        let first = self.tone.stage == ToneStage::Intro;
        let learnt = self.tone.level.as_ref().is_some_and(|level| !level.known)
            && is_known(&self.tone.music);
        self.tone.stage = ToneStage::Asking;
        self.tone.value = 0.0;
        self.tone.touched = false;
        self.freeze_level(first || learnt);
        self.tone_preview()
    }

    /// What the page stands at plays again, after what is saved played in its place. A question is
    /// then no louder than that, as the first one is; all its places move together.
    pub(super) fn tone_returns(&mut self) -> Vec<Command> {
        if self.tone.stage == ToneStage::Asking {
            self.look_at_what_plays();
            self.freeze_level(true);
        }
        self.tone_preview()
    }

    fn answer_tone(&mut self, value: Option<f64>) -> Vec<Command> {
        let Some(balance) = self.tone.balance.as_mut() else {
            return Vec::new();
        };
        balance.answer(value, &self.tone.music);
        if balance.question().is_some() {
            self.ask()
        } else {
            self.found_tone()
        }
    }

    /// No more questions: what they came to plays as saving it would leave it.
    fn found_tone(&mut self) -> Vec<Command> {
        self.tone.stage = ToneStage::Result;
        self.tone.value = 0.0;
        self.tone.touched = false;
        self.freeze_result();
        self.tone_preview()
    }

    /// Find how loud the result plays, by the music as it is known now: at the engine's own preamp.
    fn freeze_result(&mut self) {
        let Some(balance) = &self.tone.balance else {
            return;
        };
        let filters = balance.result();
        let share = share_beside(&self.beside(Part::Tone), &filters);
        let mut both = [self.sweep_playing(), scaled(filters, share)].concat();
        both.retain(|filter| filter.gain_db != 0.0);
        let loudness = self.tone.music.weights();
        let db = (ProfileSpec::new(&both, 0.0)).map_or(0.0, |spec| {
            Played::new(spec, self.hearing_rate()).loudness_db(&loudness)
        });
        let known = is_known(&self.tone.music);
        self.tone.level = Some(Level {
            loudness,
            db,
            known,
            share,
        });
    }

    /// Find the level of the question that is asked, by the music as it is known now; `capped`: no
    /// louder than what plays ([`State::played`]).
    fn freeze_level(&mut self, capped: bool) {
        let Some(balance) = &self.tone.balance else {
            return;
        };
        // Its two ends and its middle: between them the filters change evenly.
        let beside = self.beside(Part::Tone);
        let share = [-1.0, 0.0, 1.0]
            .map(|value| share_beside(&beside, &balance.at(value)))
            .into_iter()
            .fold(1.0, f64::min);
        let sweep = self.sweep_playing();
        let variants: Vec<Vec<ProfileFilter>> = (balance.positions().into_iter())
            .map(|filters| [sweep.as_slice(), &scaled(filters, share)].concat())
            .collect();
        let loudness = self.tone.music.weights();
        let mut db = loudness.level(&variants);
        if let Some(played) = self.tone.played.as_ref().filter(|_| capped) {
            db = db.min(played.loudness_db(&loudness));
        }
        let known = is_known(&self.tone.music);
        self.tone.level = Some(Level {
            loudness,
            db,
            known,
            share,
        });
    }

    /// The saved sweep's filters, while they are switched on.
    fn sweep_playing(&self) -> Vec<ProfileFilter> {
        (self.saved.as_ref()).map_or_else(Vec::new, |entry| Part::Sweep.playing(entry))
    }

    // ---- the music --------------------------------------------------------------------------

    /// The output lane's bars, on every poll: silence while nothing plays there. Nothing on the
    /// page depends on whether they are drawn anywhere.
    pub(crate) fn listen(&mut self, bars: &SpectrumFrame, now: Instant) -> Vec<Command> {
        if self.page != OcPage::Tone {
            return Vec::new();
        }
        let since = (self.tone.looked.replace(now))
            .and_then(|looked| now.checked_duration_since(looked))
            .map_or(0.0, |since| since.as_secs_f64());
        self.look_at_what_plays();
        // The sound the page cannot be heard through says nothing of what it will be heard with.
        let silence = SpectrumFrame::default();
        let bars = if self.no_tuning().is_some() {
            &silence
        } else {
            bars
        };
        let (comparing, stated) = (self.tone.comparing, self.tone.stated_db);
        let played = (self.tone.played.as_ref())
            .and_then(|played| played.design.as_ref().map(|design| (design, played.rate)));
        let does = |hz: f64| match played {
            Some((design, _)) if comparing => stated.map_or(design.loudness_db, f64::from),
            Some((design, rate)) => design.response_db(hz, rate),
            None => 0.0,
        };
        self.tone.music.hear(bars, does, since);
        let waits = self.tone.stage == ToneStage::Asking
            && !self.tone.touched
            && (self.tone.level.as_ref()).is_some_and(|level| !level.known);
        if waits && !self.tuning_rests && is_known(&self.tone.music) {
            self.freeze_level(true);
            return self.tone_preview();
        }
        Vec::new()
    }

    /// Whether the window has to look at the bars more often than anything else asks for.
    pub(crate) fn listens(&self) -> bool {
        self.page == OcPage::Tone && !self.context.hidden
    }

    /// Keep [`State::played`] at what the lane plays: the preview, or what is saved.
    fn look_at_what_plays(&mut self) {
        let previewed = self.tone.stage != ToneStage::Intro && !self.tuning_rests;
        let spec = if previewed {
            self.tone_entry().tuning_spec()
        } else {
            self.saved.as_ref().and_then(OutputCalibration::tuning_spec)
        };
        let rate = self.hearing_rate();
        let same = match (&spec, &self.tone.played) {
            (None, None) => true,
            (Some(spec), Some(played)) => *spec == played.spec && rate == played.rate,
            _ => false,
        };
        if !same {
            self.tone.played = spec.map(|spec| Played::new(spec, rate));
        }
    }

    // ---- what plays -------------------------------------------------------------------------

    /// The device's entry with the balance the page stands at in place of the saved one.
    fn tone_entry(&self) -> OutputCalibration {
        let mut entry = self.tuning_base();
        Part::Tone.put(&mut entry, &self.tone.filters);
        if self.tone.preamp_db < 0.0 {
            if entry.tuning_spec().is_none() {
                Part::Tone.put(&mut entry, &[NEXT_TO_NOTHING]);
            }
            entry.tuning_preamp_db = self.tone.preamp_db;
        }
        entry.tuning_loudness_db = self.tone.stated_db;
        entry
    }

    /// Have the lane play what the page stands at, the saved sweep beside it.
    pub(super) fn tone_preview(&mut self) -> Vec<Command> {
        self.tuning_rests = false;
        let Some(balance) = &self.tone.balance else {
            return vec![Command::Preview(None)];
        };
        match (self.tone.stage, &self.tone.level) {
            (ToneStage::Asking, Some(level)) => {
                let filters = scaled(balance.at(f64::from(self.tone.value)), level.share);
                let both = [self.sweep_playing().as_slice(), &filters].concat();
                self.tone.preamp_db = level.loudness.preamp(level.db, &both);
                self.tone.stated_db = level.stated();
                self.tone.filters = filters;
            }
            (ToneStage::Result, Some(level)) => {
                self.tone.filters = scaled(balance.result(), level.share);
                self.tone.preamp_db = 0.0;
                self.tone.stated_db = level.stated();
                self.tone.curve = curve(&self.tone.filters);
            }
            _ => return vec![Command::Preview(None)],
        }
        let entry = self.tone_entry();
        if self.tone.comparing {
            let compare = Compare {
                tuning: true,
                ..Compare::default()
            };
            vec![Command::Compared(entry, compare)]
        } else {
            vec![Command::Preview(Some(entry))]
        }
    }

    /// The window was told to stop with the page still open: "Hold to compare" is let go. The
    /// answers stay.
    pub(super) fn tone_stopped(&mut self) -> Vec<Command> {
        if std::mem::take(&mut self.tone.comparing) {
            return self.tone_preview();
        }
        Vec::new()
    }

    // ---- the view ---------------------------------------------------------------------------

    pub(super) fn tone_view(&self) -> ToneView {
        let state = &self.tone;
        let balance = state.balance.as_ref();
        let region =
            balance
                .and_then(Balance::question)
                .map_or(ToneRegion::default(), |question| match question.region {
                    Region::Bass => ToneRegion::Bass,
                    Region::LowMid => ToneRegion::LowMid,
                    Region::Mid => ToneRegion::Mid,
                    Region::Presence => ToneRegion::Presence,
                    Region::Treble => ToneRegion::Treble,
                });
        let asked = balance.map_or(0, Balance::asked);
        ToneView {
            stage: state.stage,
            listener: state.listener,
            suggested: suggested(&self.context.form_factor),
            can_play: self.no_tuning().is_none(),
            music: state.music.is_playing(),
            note: self.tuning_note(),
            saved: (self.saved.as_ref()).is_some_and(|entry| Part::Tone.is_saved(entry)),
            value: state.value,
            region,
            asked,
            most: Balance::most(),
            progress: balance.map_or(0.0, Balance::progress),
            can_undo: asked > 0,
            can_finish: balance.is_some_and(Balance::can_finish),
            curve: state.curve.clone(),
            comparing: state.comparing,
            touched: state.touched,
        }
    }
}

/// Whether there was music enough to go by: until then [`Music::weights`] are pink noise's, which
/// weigh a bass shelf the same to the last bit every time.
fn is_known(music: &Music) -> bool {
    let shelf = [ProfileFilter {
        kind: FilterKind::LowShelf,
        fc: 100.0,
        gain_db: 6.0,
        q: 0.7,
    }];
    music.weights().of(&shelf) != Loudness::pink().of(&shelf)
}

#[cfg(test)]
mod tests;
