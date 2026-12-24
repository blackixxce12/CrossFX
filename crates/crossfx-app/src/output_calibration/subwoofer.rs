//! The window's side of the subwoofer's alignment (design R-4).
//!
//! Two runs of `MeasureKind::Sub` from one place, asked for one after the other; they agree
//! (`crossfx_dsp::subwoofer::combine`), and what `align` finds is shown and played as a preview
//! until "Save". It goes into what the calibration already has: the delays, the subwoofer's
//! polarity and its level. The measurement goes past all of them, so what is found replaces what
//! the subwoofer had and never adds to it, and the other speakers keep their differences.

use std::collections::BTreeMap;
use std::time::Instant;

use crossfx_core::calibration::{
    DELAY_MS, MeasureFault, MeasureKind, MeasureOutcome, MeasureRefusal, OutputCalibration,
    Position, SubReading,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_dsp::measure::SNR_LOUDER_DB;
use crossfx_dsp::subwoofer::{Alignment, Fit, Now, WORTH_DOING_DB, align, combine};
use crossfx_ui::dialogs::output_calibration::subwoofer::{
    SUB_CROSSOVER, SUB_EARLIER, SUB_LATER, SUB_LOW_FRONTS, SUB_NO_SHARED, SUB_NOTHING,
    SUB_OFF_DELAYS, SUB_OPPOSITE_FRONTS, SUB_OTHERS, SUB_RUN, SUB_TOGETHER, SUB_TOO_FAR, SUB_UP,
};
use crossfx_ui::dialogs::output_calibration::{
    OcPage, SubwooferAction, SubwooferResult, SubwooferView, measure_fault_text,
    measure_refusal_text,
};

use super::{Command, Message, Wizard, fresh_draft, has_speakers, message_text};

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// The first of the two runs.
    first: Option<SubReading>,
    fault: Option<Fault>,
    found: Option<Found>,
}

/// Why there is no result.
#[derive(Debug, Clone, PartialEq)]
enum Fault {
    Measure(MeasureFault),
    /// The two share no range to add up in.
    NothingShared,
}

/// What both runs found, and the page's two ticks.
#[derive(Debug, Clone, Copy)]
struct Found {
    alignment: Alignment,
    snr_db: f32,
    turn: bool,
    lower: bool,
}

/// How the front pair and the subwoofer stand in an entry.
#[derive(Debug, Clone, Copy, Default)]
struct Standing {
    now: Now,
    /// Both fronts' polarity is turned.
    fronts_turned: bool,
    /// The entry's speakers part may be changed: it plays, or there is none. One that was switched
    /// off is not switched on again for the subwoofer's sake.
    speakers_free: bool,
}

/// What "Save" would keep.
#[derive(Debug, Clone)]
struct Plan {
    entry: OutputCalibration,
    /// `entry` differs from what is saved.
    changed: bool,
    /// The delay and the polarity are worth it, and in reach.
    aligned: bool,
    /// They would be worth it, and are not in reach.
    too_far: bool,
    /// How much later than now the front speakers play, ms.
    others_ms: f32,
}

fn turned(entry: &OutputCalibration, position: Position) -> bool {
    entry.invert.iter().any(|key| key == position.name())
}

fn stored(values: &BTreeMap<String, f32>, position: Position) -> f32 {
    values.get(position.name()).copied().unwrap_or(0.0)
}

fn fronts(values: &BTreeMap<String, f32>) -> f32 {
    0.5 * (stored(values, Position::FrontLeft) + stored(values, Position::FrontRight))
}

fn standing(entry: &OutputCalibration) -> Standing {
    let mut standing = Standing {
        speakers_free: entry.speakers_on || !has_speakers(entry),
        ..Standing::default()
    };
    if entry.speakers_on {
        standing.fronts_turned = turned(entry, Position::FrontLeft);
        standing.now.turned = turned(entry, Position::Lfe) != standing.fronts_turned;
        standing.now.front_db = fronts(&entry.levels_db);
        standing.now.sub_db = stored(&entry.levels_db, Position::Lfe);
    }
    if entry.timing_on {
        standing.now.delay_ms = stored(&entry.delays_ms, Position::Lfe) - fronts(&entry.delays_ms);
    }
    standing
}

/// How many decibels to turn the subwoofer down by; `None` where it is not the louder one.
fn too_loud(alignment: &Alignment, standing: &Standing) -> Option<f32> {
    let lowest = *Position::Lfe.level_range().start();
    let wanted = alignment.sub_needs_db.clamp(lowest, 0.0);
    let down = ((standing.now.sub_db - wanted) * 2.0).round() / 2.0;
    (standing.speakers_free && down >= WORTH_DOING_DB).then_some(down)
}

impl Found {
    fn new(alignment: Alignment, snr_db: f32, standing: &Standing) -> Self {
        // A polarity turned before stays until the other one is clearly the better.
        let turn = if standing.now.turned {
            let back = alignment.wired.gain_db;
            back - alignment.turned.gain_db < 0.5 || back < 3.0
        } else {
            standing.speakers_free && alignment.turn_proposed()
        };
        Self {
            alignment,
            snr_db,
            turn,
            lower: false,
        }
    }

    fn fit(&self) -> Fit {
        if self.turn {
            self.alignment.turned
        } else {
            self.alignment.wired
        }
    }
}

/// Put the subwoofer `delay_ms` behind the front pair (before it, if negative) in `entry`: where it
/// has to be before all of them, they wait, and keep their differences. How much later than now the
/// fronts play then; `None`, and nothing changed, where a delay would have to be longer than there
/// are.
///
/// Delays that are switched off do not sound, and are not switched on again for the subwoofer's
/// sake: a new one takes their place, and where there is none they stay as they are, off.
fn set_delay(entry: &mut OutputCalibration, positions: &[Position], delay_ms: f32) -> Option<f32> {
    if !entry.timing_on && delay_ms.abs() < 0.1 {
        return Some(0.0);
    }
    let old = if entry.timing_on {
        entry.delays_ms.clone()
    } else {
        BTreeMap::new()
    };
    let wanted = fronts(&old) + delay_ms;
    let all: Vec<(Position, f32)> = positions
        .iter()
        .map(|&position| {
            let kept = stored(&old, position);
            (
                position,
                if position == Position::Lfe {
                    wanted
                } else {
                    kept
                },
            )
        })
        .collect();
    // The lane takes the least of them off all (`TimingSpec`): so does what is kept.
    let least = |all: &mut dyn Iterator<Item = f32>| all.fold(f32::INFINITY, f32::min);
    let first = least(&mut all.iter().map(|&(_, ms)| ms));
    let over = |&(_, ms): &(Position, f32)| !(0.0..=*DELAY_MS.end()).contains(&(ms - first));
    if all.iter().any(over) {
        return None;
    }
    let before = fronts(&old) - least(&mut positions.iter().map(|&at| stored(&old, at)));
    entry.delays_ms = old;
    // The device's other layouts share the entry: what is kept for speakers this one lacks moves
    // with the rest. Names that are none are left alone.
    if first != 0.0 {
        entry.delays_ms.retain(|name, ms| {
            if Position::parse(name).is_some_and(|position| !positions.contains(&position)) {
                let moved = (*ms - first).clamp(*DELAY_MS.start(), *DELAY_MS.end());
                *ms = (moved * 100.0).round() / 100.0;
                return *ms > 0.0;
            }
            true
        });
    }
    for (position, ms) in all {
        let ms = ((ms - first) * 100.0).round() / 100.0;
        if ms > 0.0 {
            entry.delays_ms.insert(position.name().to_owned(), ms);
        } else {
            entry.delays_ms.remove(position.name());
        }
    }
    entry.timing_on = !entry.delays_ms.is_empty();
    Some(fronts(&entry.delays_ms) - before)
}

impl Wizard {
    /// Whether the way to the page is shown: always. Where the alignment is not possible the page
    /// says why, which a missing button would not.
    pub(super) const fn subwoofer_offered(&self) -> bool {
        true
    }

    /// What the page's controls, and the measurement page's way to it, ask for.
    pub(super) fn subwoofer_act(&mut self, action: SubwooferAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if action == SubwooferAction::Open {
            if self.page == OcPage::Measure && self.subwoofer_offered() {
                self.go(OcPage::Subwoofer, &mut commands);
                self.subwoofer = State::default();
                self.measure_refusal = None;
                self.step = 0;
            }
            return commands;
        }
        if self.page != OcPage::Subwoofer {
            return commands;
        }
        match action {
            SubwooferAction::Open => {}
            SubwooferAction::Back => {
                self.leave_subwoofer(OcPage::Measure, &mut commands);
            }
            SubwooferAction::Measure => commands.extend(self.measure_subwoofer(now)),
            SubwooferAction::Louder => {
                if self.sub_can_louder() {
                    self.step += 1;
                    commands.extend(self.measure_subwoofer(now));
                }
            }
            SubwooferAction::Turn(on) => {
                if let Some(found) = self.subwoofer.found.as_mut() {
                    found.turn = on;
                    commands.push(self.sub_preview());
                }
            }
            SubwooferAction::Lower(on) => {
                if let Some(found) = self.subwoofer.found.as_mut() {
                    found.lower = on;
                    commands.push(self.sub_preview());
                }
            }
            SubwooferAction::Save => self.save_subwoofer(&mut commands),
        }
        commands
    }

    fn leave_subwoofer(&mut self, page: OcPage, commands: &mut Vec<Command>) {
        self.go(page, commands);
        self.subwoofer = State::default();
        self.measure_refusal = None;
        // The next measurement starts quietly again.
        self.step = 0;
        commands.push(Command::Preview(None));
    }

    /// What the device's own facts say against it, before the microphone's.
    fn sub_obstacle(&self) -> Option<String> {
        if self.layout.index_of(Position::Lfe).is_none() || self.layout.front_pair().is_none() {
            return Some(measure_refusal_text(&MeasureRefusal::NoSubwooferChannel));
        }
        // One of the pair turned to make up for its cable: past the correction, as the measurement
        // goes, the two cancel each other's bass.
        let saved = self.saved.as_ref()?;
        (turned(saved, Position::FrontLeft) != turned(saved, Position::FrontRight))
            .then(|| tr(SUB_OPPOSITE_FRONTS))
    }

    /// Both runs, the first of them now; what was found before is dropped, and its preview.
    fn measure_subwoofer(&mut self, now: Instant) -> Vec<Command> {
        if self.measure_pending.is_some()
            || self.sub_obstacle().is_some()
            || self.measure_refusal_now().is_some()
        {
            return Vec::new();
        }
        self.message = None;
        self.subwoofer = State::default();
        let mut commands = vec![Command::Preview(None)];
        commands.extend(self.start_measure_request(MeasureKind::Sub, None, now));
        commands
    }

    /// The subwoofer's measurement (`MeasureKind::Sub`) came to an end, whatever page is open.
    pub(super) fn sub_measured(
        &mut self,
        outcome: Result<MeasureOutcome, MeasureFault>,
    ) -> Vec<Command> {
        let first = self.subwoofer.first.take();
        if self.page != OcPage::Subwoofer {
            return Vec::new();
        }
        let reading = match outcome {
            Ok(MeasureOutcome::Sub(reading)) => Ok(reading),
            Ok(_) => Err(MeasureFault::Interrupted),
            Err(fault) => Err(fault),
        };
        let both = match (reading, first) {
            (Ok(reading), None) => {
                if self.measure_refusal_now().is_some() {
                    // It says why itself.
                    return Vec::new();
                }
                self.subwoofer.first = Some(reading);
                return self.start_measure_request(MeasureKind::Sub, None, Instant::now());
            }
            (Ok(second), Some(first)) => combine(&first, &second),
            (Err(fault), _) => Err(fault),
        };
        match both {
            Ok(reading) => {
                let standing = standing(&self.sub_entry());
                match align(&reading, &standing.now) {
                    Some(alignment) => {
                        let found = Found::new(alignment, reading.snr_db, &standing);
                        self.subwoofer.found = Some(found);
                        return vec![self.sub_preview()];
                    }
                    None => self.subwoofer.fault = Some(Fault::NothingShared),
                }
            }
            Err(fault) => self.subwoofer.fault = Some(Fault::Measure(fault)),
        }
        Vec::new()
    }

    /// The entry the alignment, or the full range, goes into: what is saved, not what another page left unsaved.
    pub(super) fn sub_entry(&self) -> OutputCalibration {
        let saved = self.saved.as_ref();
        fresh_draft(&self.device, &self.port, saved, &self.context.name)
    }

    /// What `found` makes of the saved entry, by the page's ticks.
    fn sub_plan(&self, found: &Found) -> Plan {
        let mut entry = self.sub_entry();
        let standing = standing(&entry);
        let mut plan = Plan {
            changed: false,
            aligned: false,
            too_far: false,
            others_ms: 0.0,
            entry: entry.clone(),
        };
        let fit = found.fit();
        if fit.gain_db >= WORTH_DOING_DB {
            match set_delay(&mut entry, &self.delay_positions(), fit.delay_ms) {
                Some(others_ms) => {
                    if found.turn != standing.now.turned {
                        entry.invert.retain(|key| key != Position::Lfe.name());
                        if found.turn != standing.fronts_turned {
                            entry.invert.push(Position::Lfe.name().to_owned());
                        }
                        entry.speakers_on = true;
                    }
                    plan.aligned = true;
                    plan.others_ms = others_ms;
                }
                None => plan.too_far = true,
            }
        }
        if let Some(down) = too_loud(&found.alignment, &standing).filter(|_| found.lower) {
            let level = standing.now.sub_db - down;
            let key = Position::Lfe.name().to_owned();
            entry.levels_db.insert(key, level);
            entry.speakers_on = true;
        }
        plan.changed = entry != plan.entry;
        plan.entry = entry;
        plan
    }

    fn sub_preview(&self) -> Command {
        let plan = self.subwoofer.found.map(|found| self.sub_plan(&found));
        Command::Preview(plan.filter(|plan| plan.changed).map(|plan| plan.entry))
    }

    fn save_subwoofer(&mut self, commands: &mut Vec<Command>) {
        let Some(found) = self.subwoofer.found else {
            return;
        };
        let plan = self.sub_plan(&found);
        if !plan.changed || !self.timing_editable() || self.measure_pending.is_some() {
            return;
        }
        if self.saved.is_none() && self.others().len() >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return;
        }
        // The channel check's draft keeps it too, so its Save does not drop it.
        let entry = plan.entry;
        self.draft.speakers_on = entry.speakers_on;
        self.draft.invert.clone_from(&entry.invert);
        self.draft.levels_db.clone_from(&entry.levels_db);
        self.draft.timing_on = entry.timing_on;
        self.draft.delays_ms.clone_from(&entry.delays_ms);
        self.measure_baseline = None;
        commands.extend(self.store(entry));
        self.leave_subwoofer(OcPage::Start, commands);
    }

    fn sub_can_louder(&self) -> bool {
        let State { fault, found, .. } = &self.subwoofer;
        let quiet = match (fault, found) {
            (Some(Fault::Measure(fault)), _) => {
                matches!(
                    fault,
                    MeasureFault::TooNoisy { .. } | MeasureFault::WeakBass
                )
            }
            (Some(Fault::NothingShared), _) => false,
            (None, found) => found.is_some_and(|found| found.snr_db < SNR_LOUDER_DB),
        };
        quiet
            && self.measure_pending.is_none()
            && self.sub_obstacle().is_none()
            && self.measure_refusal_now().is_none()
            && self.step < self.last_step()
            && !self.measure_volume_limited()
    }

    /// What the page says over its buttons.
    pub(super) fn sub_message(&self) -> Option<String> {
        if let Some(message) = self.message {
            return Some(message_text(message));
        }
        if self.measure_pending.is_some() {
            let run = if self.subwoofer.first.is_some() {
                "2"
            } else {
                "1"
            };
            return Some(tr_args(SUB_RUN, &[run]));
        }
        if let Some(why) = self
            .sub_obstacle()
            .or_else(|| self.measure_refusal_message())
        {
            return Some(why);
        }
        match &self.subwoofer.fault {
            Some(Fault::Measure(fault)) => return Some(measure_fault_text(fault)),
            Some(Fault::NothingShared) => return Some(tr(SUB_NO_SHARED)),
            None => {}
        }
        let found = self.subwoofer.found?;
        let plan = self.sub_plan(&found);
        let best = (found.alignment.wired.gain_db).max(found.alignment.turned.gain_db);
        if plan.too_far {
            Some(tr(SUB_TOO_FAR))
        } else if !plan.changed && best < WORTH_DOING_DB {
            Some(tr(SUB_NOTHING))
        } else {
            None
        }
    }

    pub(super) fn subwoofer_view(&self) -> SubwooferView {
        let mic = self.effective_mic();
        let mic = (self.context.mics.iter()).find(|known| Some(&known.name) == mic.as_ref());
        let playing = self.measure_pending.is_some();
        SubwooferView {
            mic: mic.map_or_else(|| "—".to_owned(), |mic| mic.label.clone()),
            playing,
            can_measure: !playing
                && self.sub_obstacle().is_none()
                && self.measure_refusal_now().is_none(),
            can_louder: self.sub_can_louder(),
            result: (self.subwoofer.found).map(|found| self.sub_result(&found)),
        }
    }

    fn sub_result(&self, found: &Found) -> SubwooferResult {
        let standing = standing(&self.sub_entry());
        let plan = self.sub_plan(found);
        let (alignment, fit) = (&found.alignment, found.fit());
        let mut result = SubwooferResult {
            can_save: plan.changed && self.timing_editable(),
            ..SubwooferResult::default()
        };
        if fit.delay_ms.abs() >= 0.1 {
            let ms = format!("{:.1}", fit.delay_ms.abs());
            result.found.push(if fit.delay_ms < 0.0 {
                tr_args(SUB_LATER, &[&ms])
            } else {
                tr_args(SUB_EARLIER, &[&ms])
            });
        }
        if standing.speakers_free && (alignment.turn_helps() || standing.now.turned) {
            result.turn = Some(found.turn);
        }
        if plan.aligned {
            let stronger = format!("{:.0}", fit.gain_db);
            result.effect.push(tr_args(SUB_TOGETHER, &[&stronger]));
            if plan.others_ms >= 0.1 {
                let ms = format!("{:.1}", plan.others_ms);
                result.effect.push(tr_args(SUB_OTHERS, &[&ms]));
            }
            let entry = self.sub_entry();
            if !entry.timing_on && !entry.delays_ms.is_empty() && plan.entry.timing_on {
                result.effect.push(tr(SUB_OFF_DELAYS));
            }
        }
        result.lower = too_loud(alignment, &standing).map(|down| (down, found.lower));
        let up = alignment.sub_needs_db - standing.now.sub_db;
        if up >= WORTH_DOING_DB {
            result.advice.push(tr_args(SUB_UP, &[&format!("{up:.0}")]));
        }
        result.advice.push(match alignment.crossover_hz {
            Some(hz) => tr_args(SUB_CROSSOVER, &[&hz.to_string()]),
            None => tr(SUB_LOW_FRONTS),
        });
        result
    }
}

#[cfg(test)]
mod tests;
