//! The window's side of the measured microphone's file, and of the whole range it makes possible
//! (design R-2).
//!
//! The file belongs to the microphone and not to the output: it is kept as soon as it is read, for
//! every device measured with that microphone, and nothing sounds different for it. What it changes
//! is what the recordings mean: the curve is taken off the bass, the measurement page's own
//! included, and only with a file is the whole range measured at all.
//!
//! The whole range is five places, each the bass sweep and then `MeasureKind::Full`. All of them
//! give the room's cuts and a response for the front pair (`crossfx_dsp::full_range`), played as a
//! preview until "Save". A measurement goes past both, so they replace what was saved. A place
//! measured again keeps its old recording until the new one is whole.

use std::time::Instant;

use crossfx_core::calibration::{
    BassPosition, FullReading, MOST_ENTRIES, MeasureFault, MeasureKind, MeasureOutcome,
    OutputCalibration, Position, ResponseFilter, ResponseSpec, RoomCut,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::mic_file::{self, MicCalibration, Refusal};
use crossfx_dsp::full_range::{self, Analysis};
use crossfx_dsp::measure::{RoomAnalysis, SNR_LOUDER_DB, analyse_room, bass_grid};
use crossfx_dsp::side_eq::verify_response;
use crossfx_ui::dialogs::output_calibration::mic_file::{
    FULL_DIFFER, FULL_LOW_RATE, FULL_NEEDS_FILE, FULL_NOTHING, MIC_COMMAS, MIC_NOT_A_FILE,
    MIC_TOO_NARROW,
};
use crossfx_ui::dialogs::output_calibration::{
    BASS_HEADING, COULD_NOT_READ, FULL_RANGE, FullRangeResult, FullRangeView, LINE_NOT_SUPPORTED,
    MEASURING, MicFileAction, MicFileInfo, MicFileView, NO_BOOM, NO_SIDES, OcPage, PLACE_N,
    PlaceRow, measure_fault_text,
};

use super::{Command, Message, MicOption, Wizard, marker_conflicts, message_text};

/// The places measured, as for the room's bass.
const PLACES: usize = 5;

/// What the page keeps while the window is open.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// Why the file last chosen is not used.
    refused: Option<FileProblem>,
    /// The measurement of the whole range, once it was gone on to.
    full: Option<Full>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileProblem {
    Refused(Refusal),
    Unreadable,
}

/// The whole range's measurement.
#[derive(Debug, Clone, Default)]
struct Full {
    /// The file the places are measured with: another one, or its tick turned, and they are
    /// measured afresh.
    with: MicCalibration,
    bass: [Option<BassPosition>; PLACES],
    range: [Option<FullReading>; PLACES],
    /// The place being measured, or measured last, and its bass while its whole range plays.
    place: usize,
    place_bass: Option<BassPosition>,
    fault: Option<Fault>,
    /// The worse of the last place's signal-to-noise ratios, dB.
    snr_db: Option<f32>,
    found: Option<Found>,
}

#[derive(Debug, Clone, PartialEq)]
enum Fault {
    Measure(MeasureFault),
    /// The file and the recordings share too little of the range.
    TooNarrow,
}

/// What the five places say.
#[derive(Debug, Clone)]
struct Found {
    room: RoomAnalysis,
    response: Analysis,
}

/// `positions` with what the microphone adds taken off, by its file if it has one. Under and over
/// what the file covers its nearest value holds: the shape there is the recording's own.
pub(super) fn without_the_microphone(
    mut positions: Vec<BassPosition>,
    mic: Option<&MicCalibration>,
) -> Vec<BassPosition> {
    let Some(mic) = mic else {
        return positions;
    };
    let (low, high) = mic.range_hz();
    let grid = bass_grid();
    for position in &mut positions {
        for (db, &hz) in position.response_db.iter_mut().zip(&grid) {
            let hz = (hz as f32).max(low).min(high);
            *db -= mic.excess_db(hz).unwrap_or(0.0);
        }
    }
    positions
}

impl Found {
    fn of(full: &Full) -> Result<Self, Fault> {
        let bass: Vec<BassPosition> = full.bass.iter().flatten().cloned().collect();
        let bass = without_the_microphone(bass, Some(&full.with));
        let room = analyse_room(&bass, 48_000.0).map_err(Fault::Measure)?;
        let readings: Vec<FullReading> = full.range.iter().flatten().cloned().collect();
        let excess = |hz| full.with.excess_db(hz);
        let mut response = full_range::analyse(&readings, excess).ok_or(Fault::TooNarrow)?;
        // What the lane would refuse is neither offered nor kept.
        if verify_response(&response.spec).is_err() {
            response.spec = ResponseSpec::NONE;
            response.after_db = response.before_db.clone();
        }
        Ok(Self { room, response })
    }

    /// `entry` with what was found, in place of what it had.
    fn put_into(&self, entry: &mut OutputCalibration) {
        entry.room_cuts = self.room.cuts.iter().map(RoomCut::text).collect();
        entry.room_on = !entry.room_cuts.is_empty();
        let texts = |filters: &[ResponseFilter]| filters.iter().map(ResponseFilter::text).collect();
        let corrects = self.response.corrects();
        let spec = if corrects {
            self.response.spec
        } else {
            ResponseSpec::NONE
        };
        entry.response_left = texts(spec.left());
        entry.response_right = texts(spec.right());
        entry.response_on = corrects;
    }
}

impl Wizard {
    /// Whether the way to the page is shown: always. What it cannot do, and why, it says itself.
    pub(super) const fn mic_file_offered(&self) -> bool {
        true
    }

    fn mic(&self) -> Option<&MicOption> {
        let name = self.effective_mic()?;
        self.context.mics.iter().find(|mic| mic.name == name)
    }

    /// The file of the microphone picked, if it has one.
    pub(super) fn mic_file(&self) -> Option<&MicCalibration> {
        let name = self.effective_mic()?;
        (self.context.mic_files.iter()).find(|file| file.device == name && file.is_valid())
    }

    /// The one file kept for a microphone of this name under another identifier, which another USB
    /// port gives it. Of two there is no telling which.
    fn mic_file_offer(&self) -> Option<&MicCalibration> {
        let mic = self.mic().filter(|_| self.mic_file().is_none())?;
        let mut same = (self.context.mic_files.iter())
            .filter(|file| !mic.label.is_empty() && file.name == mic.label && file.is_valid());
        same.next().filter(|_| same.next().is_none())
    }

    /// Keep `file` for the microphone picked.
    fn keep_mic_file(&mut self, mut file: MicCalibration) -> Vec<Command> {
        let Some(mic) = self.mic() else {
            return Vec::new();
        };
        file.device.clone_from(&mic.name);
        file.name.clone_from(&mic.label);
        self.mic_file = State::default();
        mic_file::keep(&mut self.context.mic_files, file.clone());
        vec![Command::KeepMicFile(file)]
    }

    /// What the page's controls, the measurement page's way to it and the start page's switch ask
    /// for.
    pub(super) fn mic_file_act(&mut self, action: MicFileAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            MicFileAction::Open => {
                if self.page == OcPage::Measure && self.mic_file_offered() {
                    self.go(OcPage::MicFile, &mut commands);
                    self.mic_file = State::default();
                    self.measure_refusal = None;
                    self.step = 0;
                }
                return commands;
            }
            MicFileAction::ResponseOn(on) => {
                if self.timing_editable()
                    && let Some(mut entry) = self.saved.clone()
                {
                    entry.response_on = on;
                    self.draft.response_on = on;
                    commands.extend(self.store(entry));
                }
                return commands;
            }
            _ => {}
        }
        if self.page != OcPage::MicFile {
            return commands;
        }
        let measuring = self.mic_file.full.is_some();
        match action {
            MicFileAction::Open | MicFileAction::ResponseOn(_) => {}
            MicFileAction::Back => {
                let page = if measuring {
                    OcPage::MicFile
                } else {
                    OcPage::Measure
                };
                self.leave_full_range(page, &mut commands);
            }
            MicFileAction::UseSaved => {
                if !measuring && let Some(file) = self.mic_file_offer().cloned() {
                    commands.extend(self.keep_mic_file(file));
                }
            }
            MicFileAction::Inverted(on) => {
                if !measuring && let Some(mut file) = self.mic_file().cloned() {
                    file.inverted = on;
                    commands.extend(self.keep_mic_file(file));
                }
            }
            MicFileAction::Remove => {
                if !measuring && let Some(device) = self.mic_file().map(|file| file.device.clone())
                {
                    (self.context.mic_files).retain(|file| file.device != device);
                    self.mic_file = State::default();
                    commands.push(Command::RemoveMicFile(device));
                }
            }
            MicFileAction::Full => {
                if !measuring && self.can_measure_full_range() {
                    self.message = None;
                    self.mic_file = State {
                        full: self.fresh_full_range(),
                        ..State::default()
                    };
                }
            }
            MicFileAction::Place(place) => commands.extend(self.measure_place(place, now)),
            MicFileAction::Louder => {
                if self.full_range_can_louder()
                    && let Some(place) = self.mic_file.full.as_ref().map(|full| full.place)
                {
                    self.step += 1;
                    commands.extend(self.measure_place(place, now));
                }
            }
            MicFileAction::Save => self.save_full_range(&mut commands),
        }
        commands
    }

    fn leave_full_range(&mut self, page: OcPage, commands: &mut Vec<Command>) {
        self.go(page, commands);
        self.mic_file = State::default();
        self.measure_refusal = None;
        // The next measurement starts quietly again.
        self.step = 0;
        commands.push(Command::Preview(None));
    }

    /// A file chosen, dropped or pasted while the page is open ([`Wizard::import`]).
    pub(super) fn mic_file_import(
        &mut self,
        name: Option<&str>,
        bytes: Option<&[u8]>,
    ) -> Vec<Command> {
        // The places measured stand for the file they began with.
        if self.mic_file.full.is_some() || self.mic().is_none() {
            return Vec::new();
        }
        let read = bytes
            .ok_or(FileProblem::Unreadable)
            .and_then(|bytes| mic_file::parse(bytes).map_err(FileProblem::Refused));
        match read {
            Ok(parsed) => self.keep_mic_file(MicCalibration {
                file: name.map(mic_file::shown_name).unwrap_or_default(),
                serial: parsed.serial,
                low_hz: parsed.low_hz,
                high_hz: parsed.high_hz,
                points_db: parsed.points_db,
                ..MicCalibration::default()
            }),
            Err(problem) => {
                // The file there was stays.
                self.mic_file.refused = Some(problem);
                Vec::new()
            }
        }
    }

    // ---- the whole range --------------------------------------------------------------------

    /// What stands against the measurement before the microphone's and the device's own state do.
    fn full_range_obstacle(&self) -> Option<String> {
        if self.layout.front_pair().is_none() {
            return Some(tr(NO_SIDES));
        }
        // Said here, before a place's bass plays for nothing: the lane only drops the sweeps after
        // it, which looks like an interruption.
        let rate = self.context.output_rate;
        if rate != 0 && !full_range::fits(f64::from(rate)) {
            return Some(tr(FULL_LOW_RATE));
        }
        self.mic_file().is_none().then(|| tr(FULL_NEEDS_FILE))
    }

    fn can_measure_full_range(&self) -> bool {
        self.measure_pending.is_none()
            && self.full_range_obstacle().is_none()
            && self.measure_refusal_now().is_none()
    }

    fn fresh_full_range(&self) -> Option<Full> {
        let with = self.mic_file()?.clone();
        Some(Full {
            with,
            ..Full::default()
        })
    }

    /// The bass of `place`, and its whole range after it.
    fn measure_place(&mut self, place: usize, now: Instant) -> Vec<Command> {
        if self.mic_file.full.is_none() || place >= PLACES || !self.can_measure_full_range() {
            return Vec::new();
        }
        self.message = None;
        let mut commands = Vec::new();
        // Another microphone took this one's place, and has a file of its own.
        if self.mic_file.full.as_ref().map(|full| &full.with) != self.mic_file() {
            self.mic_file.full = self.fresh_full_range();
            commands.push(Command::Preview(None));
        }
        let Some(full) = self.mic_file.full.as_mut() else {
            return commands;
        };
        full.place = place;
        full.place_bass = None;
        full.fault = None;
        full.snr_db = None;
        commands.extend(self.start_measure_request(MeasureKind::Bass, Some(place), now));
        commands
    }

    /// A measurement of the page, a place's bass or its whole range, came to an end, whatever page
    /// is open.
    pub(super) fn full_measured(
        &mut self,
        outcome: Result<MeasureOutcome, MeasureFault>,
    ) -> Vec<Command> {
        let refused = self.measure_refusal_now().is_some();
        let on_page = self.page == OcPage::MicFile;
        let Some(full) = self.mic_file.full.as_mut().filter(|_| on_page) else {
            return Vec::new();
        };
        let bass = full.place_bass.take();
        let fault = match (outcome, bass) {
            (Ok(MeasureOutcome::Bass(bass)), None) => {
                full.snr_db = Some(bass.snr_db);
                if marker_conflicts(&full.bass, full.place, bass.marker_db) {
                    MeasureFault::GainMoved
                } else if refused {
                    // The page says why itself.
                    return Vec::new();
                } else {
                    full.place_bass = Some(bass);
                    let place = Some(full.place);
                    let kind = MeasureKind::Full {
                        channels: [Some(Position::FrontLeft), Some(Position::FrontRight)],
                    };
                    return self.start_measure_request(kind, place, Instant::now());
                }
            }
            (Ok(MeasureOutcome::Full(reading)), Some(bass)) => {
                full.snr_db = Some(bass.snr_db.min(reading.snr_db));
                full.bass[full.place] = Some(bass);
                full.range[full.place] = Some(reading);
                if full.range.iter().any(Option::is_none) {
                    return Vec::new();
                }
                match Found::of(full) {
                    Ok(found) => full.found = Some(found),
                    Err(fault) => {
                        full.found = None;
                        full.fault = Some(fault);
                    }
                }
                return vec![self.full_range_preview()];
            }
            (Ok(_), _) => MeasureFault::Interrupted,
            (Err(fault), _) => fault,
        };
        full.fault = Some(Fault::Measure(fault));
        Vec::new()
    }

    /// The saved entry with what was found, if that changes it.
    fn full_range_entry(&self) -> Option<OutputCalibration> {
        let found = self.mic_file.full.as_ref()?.found.as_ref()?;
        let before = self.sub_entry();
        let mut entry = before.clone();
        found.put_into(&mut entry);
        (entry != before).then_some(entry)
    }

    fn full_range_preview(&self) -> Command {
        let entry = self.full_range_entry();
        Command::Preview(entry.map(|entry| self.as_saved(entry)))
    }

    fn save_full_range(&mut self, commands: &mut Vec<Command>) {
        let Some(entry) = self.full_range_entry() else {
            return;
        };
        if !self.timing_editable() || self.measure_pending.is_some() {
            return;
        }
        if self.saved.is_none() && self.others().len() >= MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return;
        }
        // The channel check's draft keeps it too, so its Save does not drop it.
        self.draft.room_on = entry.room_on;
        self.draft.room_cuts.clone_from(&entry.room_cuts);
        self.draft.response_on = entry.response_on;
        (self.draft.response_left).clone_from(&entry.response_left);
        (self.draft.response_right).clone_from(&entry.response_right);
        self.measure_baseline = None;
        commands.extend(self.store(entry));
        self.leave_full_range(OcPage::Start, commands);
    }

    fn full_range_can_louder(&self) -> bool {
        let Some(full) = &self.mic_file.full else {
            return false;
        };
        let quiet = match &full.fault {
            Some(Fault::Measure(MeasureFault::TooNoisy { .. })) => true,
            Some(_) => false,
            None => full.snr_db.is_some_and(|snr_db| snr_db < SNR_LOUDER_DB),
        };
        quiet
            && self.can_measure_full_range()
            && self.step < self.last_step()
            && !self.measure_volume_limited()
    }

    // ---- what it says -----------------------------------------------------------------------

    /// What the page says over its buttons.
    pub(super) fn mic_file_message(&self) -> Option<String> {
        if let Some(message) = self.message {
            return Some(message_text(message));
        }
        if self.measure_pending.is_some() {
            return Some(tr(MEASURING));
        }
        if let Some(problem) = self.mic_file.refused {
            return Some(match problem {
                FileProblem::Unreadable => tr(COULD_NOT_READ),
                FileProblem::Refused(Refusal::Line(line)) => {
                    tr_args(LINE_NOT_SUPPORTED, &[&line.to_string()])
                }
                FileProblem::Refused(Refusal::Commas) => tr(MIC_COMMAS),
                FileProblem::Refused(Refusal::NotAMicrophone) => tr(MIC_NOT_A_FILE),
                FileProblem::Refused(Refusal::TooNarrow) => tr(MIC_TOO_NARROW),
            });
        }
        if let Some(why) = (self.full_range_obstacle()).or_else(|| self.measure_refusal_message()) {
            return Some(why);
        }
        match self.mic_file.full.as_ref()?.fault.as_ref()? {
            Fault::Measure(fault) => Some(measure_fault_text(fault)),
            Fault::TooNarrow => Some(tr(MIC_TOO_NARROW)),
        }
    }

    pub(super) fn mic_file_view(&self) -> MicFileView {
        let mic = self.mic();
        MicFileView {
            mic: mic.map_or_else(|| "—".to_owned(), |mic| mic.label.clone()),
            has_mic: mic.is_some(),
            file: self.mic_file().map(info),
            offer: self.mic_file_offer().map(|file| {
                if file.file.is_empty() {
                    file.name.clone()
                } else {
                    file.file.clone()
                }
            }),
            can_measure: self.can_measure_full_range(),
            full: (self.mic_file.full.as_ref()).map(|full| self.full_range_view(full)),
        }
    }

    fn full_range_view(&self, full: &Full) -> FullRangeView {
        let playing = self.measure_pending.is_some();
        FullRangeView {
            places: (full.range.iter().enumerate())
                .map(|(index, reading)| PlaceRow {
                    label: tr_args(PLACE_N, &[&(index + 1).to_string()]),
                    done: reading.is_some(),
                    active: playing && full.place == index,
                })
                .collect(),
            playing,
            can_louder: self.full_range_can_louder(),
            result: full.found.as_ref().map(|found| FullRangeResult {
                notes: notes(found),
                curves: [0, 1].map(|side| {
                    [&found.response.before_db, &found.response.after_db].map(|curves| {
                        let hz = found.response.hz.iter().copied();
                        hz.zip(curves[side].iter().copied()).collect()
                    })
                }),
                can_save: self.full_range_entry().is_some() && self.timing_editable(),
            }),
        }
    }

    /// The start page's switch, for a response that is saved.
    pub(super) fn response_switch(&self) -> Option<bool> {
        let entry = self.saved.as_ref()?;
        is_saved(entry).then_some(entry.response_on)
    }
}

/// `file` as the page shows it.
fn info(file: &MicCalibration) -> MicFileInfo {
    let grid = mic_file::grid(file.low_hz, file.high_hz);
    MicFileInfo {
        name: file.file.clone(),
        serial: file.serial.clone(),
        low_hz: file.low_hz,
        high_hz: file.high_hz,
        at_10_khz_db: file.excess_db(10_000.0),
        inverted: file.inverted,
        curve: (grid.into_iter())
            .filter_map(|hz| Some((hz as f32, file.excess_db(hz as f32)?)))
            .collect(),
    }
}

/// What is done about the bass, by its numbers, and about the range above it.
fn notes(found: &Found) -> Vec<String> {
    let cuts: Vec<String> = (found.room.cuts.iter())
        .map(|cut| format!("{:.0} Hz −{:.1} dB", cut.fc, -cut.gain_db))
        .collect();
    let mut notes = vec![if cuts.is_empty() {
        tr(NO_BOOM)
    } else {
        format!("{}: {}", tr(BASS_HEADING), cuts.join(", "))
    }];
    if found.response.places_differ {
        notes.push(tr(FULL_DIFFER));
    } else if !found.response.corrects() {
        notes.push(tr(FULL_NOTHING));
    }
    notes
}

fn is_saved(entry: &OutputCalibration) -> bool {
    !entry.response_left.is_empty() || !entry.response_right.is_empty()
}

/// What plays of the full-range response, in the window's words: asked of the spec the lane plays,
/// as for the hearing check. Filters that are each in range and together need too low a preamp
/// are a spec and do not play; whoever saves a response asks `verify_response` first, which is too
/// slow for a tooltip.
pub(super) fn summary(entry: &OutputCalibration) -> Option<String> {
    let spec = entry.response_spec().ok().flatten();
    spec.map(|_| tr(FULL_RANGE))
}

#[cfg(test)]
mod tests;
