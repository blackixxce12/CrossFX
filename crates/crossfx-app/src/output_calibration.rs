//! The calibration window's state machine (AGENTS.md 3.13, design §4 and §5): the channel check
//! of one output device — its sides, the phase of a pair of separate speakers, its middle — and
//! what of it is saved.
//!
//! [`Wizard`] runs the pages and answers; the app hands it what it needs to know
//! ([`Context`]) and carries out what it asks for ([`Command`]): a test sound
//! (`UiToAudio::PlayProbe`), a stop, a preview of the entry being made, the entry saved or removed.
//! Drawing is `crossfx_ui::dialogs::output_calibration`.
//!
//! **The rules of hearing** (design §4.1), which nothing here may loosen:
//!
//! * Every test sound is asked for under the headphones' low cap until the user says "speakers"
//!   on the second page: the device's own type never unlocks the speakers' row.
//! * "Louder" raises the cap by one step and plays the same channel again; nothing else does. The
//!   step and the answer are forgotten with each opening of the window and each change of device
//!   or port. With a volume leveller behind CrossFX, headphones stay at the first two steps.
//! * A sound ends by itself (the lane counts it); it also ends on Stop, Escape, another page, the
//!   window closed or hidden, the power or the sound mode changed. One that has not started three
//!   seconds after it was asked for is given up, and the page says that it could not be played.
//! * No device's volume is written: the levels set here are the lane's own cuts.

use std::time::Instant;

use crossfx_core::calibration::{
    Layout, Listening, OutputCalibration, PROBE_START_LIMIT, Position, ProbePhase, ProbeRefusal,
    ProbeReport, ProbeRequest, ProbeSound, ProfileFilter, ProfileSpec,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::profile_file::{self, Refusal};
use crossfx_dsp::correction;
use crossfx_ui::dialogs::output_calibration::{
    ABOVE_FULL, BALANCE_OFF_CENTRE, CHANNEL_CHECK, COULD_NOT_PLAY, COULD_NOT_READ, ChannelRow,
    DO_NOT_MATCH, GRAPHIC_EQ, HEADPHONE_PROFILE, Heard, LARGE_DIFFERENCE, LINE_NOT_SUPPORTED,
    LOWERS_TOO_MUCH, Listener, NO_SUBWOOFER, NOT_A_PROFILE, NOTHING_SAVED, ORIGINAL_SOUND,
    OcAction, OcPage, OutputCalibrationView, POLARITY_CORRECTED, PROCESSED_BY, Pick, ProfileView,
    SAVED_OFF, SEEMS_SILENT, SIDES_SWAPPED, SOUND_MUTED, SWAPPED, TOO_MANY, TOO_MANY_FILTERS,
    TURN_UP, channel_label, decibels,
};

/// How many pairs of sounds the phase page plays before it offers the correction: all of them
/// picked as the fuller, which a guesser does once in 32 times (design §5.2).
pub(crate) const PHASE_ROUNDS: u8 = 5;

/// How far the middle page's centre slider goes either way, dB: the front pair's cut.
const CENTRE_RANGE_DB: f32 = 6.0;

/// What the window asks of the app.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    Play(ProbeRequest),
    Stop,
    /// Play this entry in place of the saved one (`UiToAudio::PreviewOutputCalibration`); `None`
    /// ends the preview.
    Preview(Option<OutputCalibration>),
    /// Keep this entry in the table, in place of the one for its device and port.
    Save(OutputCalibration),
    /// Drop the entry of this device and port.
    Remove(String, String),
    /// The window is done.
    Close,
    /// Play this entry in place of the saved one with its profile resting, level-matched ("Hold
    /// to compare").
    Compared(OutputCalibration),
    /// Open this address in the user's browser.
    OpenLink(&'static str),
}

/// Where a headphone profile is found (design §2): opened in the user's browser, never fetched by
/// CrossFX.
pub(crate) const AUTOEQ: &str = "https://autoeq.app/";

/// Why a chosen, dropped or pasted file gives no profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileProblem {
    File(Refusal),
    /// It would need less preamp than −15 dB at some rate (design §3.2).
    LowersTooMuch,
    /// The file could not be read at all.
    Unreadable,
}

/// The profile the profile's page shows: the saved one, or one just read.
#[derive(Debug, Clone, PartialEq)]
struct ProfileDraft {
    name: String,
    preamp_db: f32,
    /// In the settings' form ([`ProfileFilter::text`]).
    filters: Vec<String>,
    /// The filters' curve at 48 kHz, `(Hz, dB)`.
    curve: Vec<(f32, f32)>,
    /// How much quieter the profile makes the sound, dB (positive).
    quieter_db: f32,
}

impl ProfileDraft {
    /// The draft of a profile, or why it cannot play: it is designed at every rate the self-test
    /// checks, so one that plays nowhere is refused here, not silently later.
    fn new(
        name: String,
        preamp_db: f32,
        filters: &[ProfileFilter],
    ) -> Result<Self, ProfileProblem> {
        let spec = ProfileSpec::new(filters, preamp_db)
            .ok_or(ProfileProblem::File(Refusal::NotAProfile))?;
        for rate in correction::CHECKED_RATES {
            match correction::design(&spec, rate) {
                Ok(_) => {}
                Err(correction::Refused::TooMuchBoost { .. }) => {
                    return Err(ProfileProblem::LowersTooMuch);
                }
                Err(correction::Refused::Unstable) => {
                    return Err(ProfileProblem::File(Refusal::NotAProfile));
                }
            }
        }
        correction::verify(&spec).map_err(|_| ProfileProblem::File(Refusal::NotAProfile))?;
        let rate = 48_000.0;
        let design = correction::design(&spec, rate)
            .map_err(|_| ProfileProblem::File(Refusal::NotAProfile))?;
        const POINTS: usize = 160;
        let curve = (0..POINTS)
            .map(|point| {
                let hz = 20.0 * 1000.0_f64.powf(point as f64 / (POINTS - 1) as f64);
                (
                    hz as f32,
                    (design.response_db(hz, rate) - design.preamp_db) as f32,
                )
            })
            .collect();
        Ok(Self {
            name,
            preamp_db,
            filters: filters.iter().map(ProfileFilter::text).collect(),
            curve,
            quieter_db: (-design.loudness_db).max(0.0) as f32,
        })
    }

    /// The saved entry's profile, if it has one that reads.
    fn of(entry: &OutputCalibration) -> Option<Self> {
        if entry.filters.is_empty() {
            return None;
        }
        let filters = entry
            .filters
            .iter()
            .map(|text| ProfileFilter::parse(text))
            .collect::<Option<Vec<_>>>()?;
        Self::new(entry.profile.clone(), entry.preamp_db, &filters).ok()
    }

    /// `entry` with this profile, switched on.
    fn put_into(&self, entry: &mut OutputCalibration) {
        entry.profile.clone_from(&self.name);
        entry.preamp_db = self.preamp_db;
        entry.filters.clone_from(&self.filters);
        entry.profile_on = true;
    }

    fn is_in(&self, entry: &OutputCalibration) -> bool {
        entry.profile_on
            && entry.profile == self.name
            && entry.preamp_db.to_bits() == self.preamp_db.to_bits()
            && entry.filters == self.filters
    }
}

/// `entry` without its profile.
fn without_profile(entry: &mut OutputCalibration) {
    entry.profile.clear();
    entry.preamp_db = 0.0;
    entry.filters.clear();
    entry.profile_on = false;
}

/// What the window needs to know of the app at a moment.
#[derive(Debug, Clone, Default)]
pub(crate) struct Context {
    /// The table of calibrations, as saved.
    pub table: Vec<OutputCalibration>,
    /// The device's name, and what kind of device it says it is (`AudioDevice::form_factor`).
    pub name: String,
    pub form_factor: String,
    /// «Like the original FxSound LLC» plays its own sound: the calibration is off.
    pub original_sound: bool,
    /// CrossFX's Balance is off the middle.
    pub balance_off_centre: bool,
    /// The product whose effects process the device's sound, if one is known to.
    pub processed_by: Option<String>,
    /// A volume leveller works behind CrossFX on the device.
    pub leveller: bool,
    /// The swap and the polarity need the tick "I do not plug headphones into this device"
    /// (design §5.2: Windows, a card that may have its socket on the same endpoint).
    pub ask_socket: bool,
}

/// The test sound asked for last, and how it went.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sent {
    generation: u32,
    sound: ProbeSound,
    at: Instant,
    /// The lane said it plays it, or played it.
    started: bool,
    over: bool,
}

/// What the page says over its buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    TurnUp,
    Silent { subwoofer: bool },
    Swapped,
    DoNotMatch,
    Muted,
    AboveFull,
    CouldNotPlay,
    TooMany,
    LargeDifference,
    Profile(ProfileProblem),
}

/// The phase page's rounds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct PhaseRounds {
    inverted_first: bool,
    /// A pair has been played since the last answer.
    played: bool,
    inverted_picks: u8,
    offer: bool,
    /// The polarity the page found, which the correction turns the right speaker of.
    before: Vec<String>,
    used: bool,
}

/// The window (module docs).
#[derive(Debug, Clone)]
pub(crate) struct Wizard {
    device: String,
    port: String,
    layout: Layout,
    page: OcPage,
    /// The entry as it was when the window opened, or as the start page's switches left it.
    saved: Option<OutputCalibration>,
    /// What the check makes of the speakers: swap, polarity, levels.
    draft: OutputCalibration,
    listener: Option<Listener>,
    step: u8,
    heard: Vec<Option<Heard>>,
    current: Option<usize>,
    message: Option<Message>,
    offer_swap: bool,
    mono: bool,
    phase: PhaseRounds,
    socket_ticked: bool,
    sent: Option<Sent>,
    generation: u32,
    slider_limits: bool,
    random: u64,
    context: Context,
    /// The profile the profile's page shows and previews.
    profile: Option<ProfileDraft>,
    /// "Hold to compare" is held.
    comparing: bool,
}

impl Wizard {
    /// The window for the output lane's `device` and `port`, its channels `layout`.
    pub(crate) fn open(
        device: &str,
        port: &str,
        layout: Layout,
        context: Context,
        now: Instant,
    ) -> Self {
        let saved = crossfx_core::calibration::find(&context.table, device, port).cloned();
        let draft = fresh_draft(device, port, saved.as_ref(), &context.name);
        let channels = layout.len();
        Self {
            device: device.to_owned(),
            port: port.to_owned(),
            layout,
            page: OcPage::Start,
            saved,
            draft,
            listener: None,
            step: 0,
            heard: vec![None; channels],
            current: None,
            message: None,
            offer_swap: false,
            mono: false,
            phase: PhaseRounds::default(),
            socket_ticked: false,
            sent: None,
            generation: 0,
            slider_limits: false,
            random: seed(now),
            context,
            profile: None,
            comparing: false,
        }
    }

    /// Whether the window is for this place.
    pub(crate) fn is_for(&self, device: &str, port: &str) -> bool {
        self.device == device && self.port == port
    }

    /// New facts from the app: its table, the warnings.
    pub(crate) fn set_context(&mut self, context: Context) {
        self.context = context;
    }

    /// A test sound is asked for or plays: the window redraws at the frame rate.
    pub(crate) fn is_live(&self) -> bool {
        self.sent.is_some_and(|sent| !sent.over)
    }

    // ---- the engine's word ------------------------------------------------------------------

    /// The output lane's meters' report, on every poll; and whether a sound not yet started has
    /// waited too long (design §4.4).
    pub(crate) fn tick(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        let Some(mut sent) = self.sent.filter(|sent| !sent.over) else {
            return Vec::new();
        };
        let mut commands = Vec::new();
        if report.generation == sent.generation {
            match report.phase {
                ProbePhase::Playing => {
                    sent.started = true;
                    self.slider_limits = report.slider_limits;
                }
                ProbePhase::Ended => {
                    sent.started = true;
                    sent.over = true;
                    self.slider_limits = report.slider_limits;
                    if matches!(sent.sound, ProbeSound::Phase { .. }) {
                        self.phase.played = true;
                    }
                }
                ProbePhase::Muted => {
                    sent.over = true;
                    self.message = Some(Message::Muted);
                }
                ProbePhase::Dropped => {
                    sent.over = true;
                    self.message = Some(Message::CouldNotPlay);
                }
                ProbePhase::Idle | ProbePhase::Waiting => {}
            }
        }
        if !sent.started && !sent.over && now.saturating_duration_since(sent.at) > PROBE_START_LIMIT
        {
            sent.over = true;
            self.message = Some(Message::CouldNotPlay);
            commands.push(Command::Stop);
        }
        self.sent = Some(sent);
        commands
    }

    /// The engine would not play the request `generation`.
    pub(crate) fn refused(&mut self, generation: u32, reason: ProbeRefusal) {
        if let Some(sent) = self
            .sent
            .as_mut()
            .filter(|sent| sent.generation == generation)
        {
            sent.over = true;
            self.message = Some(match reason {
                ProbeRefusal::AboveFull => Message::AboveFull,
                ProbeRefusal::Elsewhere => Message::CouldNotPlay,
            });
        }
    }

    /// The power, the sound mode, the system's sleep or the window's going: a sound stops, and
    /// "Hold to compare" is let go (its release may never arrive).
    pub(crate) fn interrupt(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        if self.comparing {
            self.comparing = false;
            commands.extend(self.profile_preview());
        }
        commands
    }

    /// Whether a file dropped on the window, or text pasted into it, is a profile for it: the
    /// profile's page is open.
    pub(crate) fn takes_profile(&self) -> bool {
        self.page == OcPage::Profile
    }

    /// A file chosen, dropped or pasted on the profile's page: `name` is the file's (`None` for
    /// pasted text), `bytes` what it holds. It is read whole or refused whole (design §5.4), and a
    /// profile read plays at once as a preview.
    pub(crate) fn import(&mut self, name: Option<&str>, bytes: Option<&[u8]>) -> Vec<Command> {
        if self.page != OcPage::Profile {
            return Vec::new();
        }
        let read = bytes
            .ok_or(ProfileProblem::Unreadable)
            .and_then(|bytes| profile_file::parse(bytes).map_err(ProfileProblem::File))
            .and_then(|parsed| {
                let name = name.map(profile_file::profile_name).unwrap_or_default();
                ProfileDraft::new(name, parsed.preamp_db, &parsed.filters)
            });
        match read {
            Ok(draft) => {
                self.profile = Some(draft);
                self.message = None;
                self.comparing = false;
                self.profile_preview()
            }
            Err(problem) => {
                // What played stays: a refused file changes nothing.
                self.message = Some(Message::Profile(problem));
                Vec::new()
            }
        }
    }

    /// The entry the profile's page previews: the saved one, or a new one, with the shown
    /// profile switched on.
    fn profile_entry(&self) -> Option<OutputCalibration> {
        let draft = self.profile.as_ref()?;
        let mut entry = self
            .saved
            .clone()
            .unwrap_or_else(|| fresh_draft(&self.device, &self.port, None, &self.context.name));
        draft.put_into(&mut entry);
        Some(entry)
    }

    fn profile_preview(&self) -> Vec<Command> {
        match self.profile_entry() {
            Some(entry) if self.comparing => vec![Command::Compared(entry)],
            Some(entry) => vec![Command::Preview(Some(entry))],
            None => Vec::new(),
        }
    }

    /// Onto the profile's page: the saved profile, if any, is shown and plays (also when it was
    /// switched off, so that comparing means the same thing either way).
    fn open_profile(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Profile, commands);
        self.comparing = false;
        self.profile = self.saved.as_ref().and_then(ProfileDraft::of);
        commands.extend(self.profile_preview());
    }

    /// Off the profile's page to the start, keeping what is saved and playing it again.
    fn leave_profile(&mut self, commands: &mut Vec<Command>) {
        self.comparing = false;
        self.profile = None;
        commands.push(Command::Preview(None));
        self.go(OcPage::Start, commands);
    }

    fn save_profile(&mut self, commands: &mut Vec<Command>) {
        let Some(mut entry) = self.profile_entry() else {
            return;
        };
        if self.saved.is_none() && self.others().len() >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return;
        }
        if let Some(draft) = &self.profile {
            // The channel check's draft keeps the profile too, so its Save does not drop it.
            draft.put_into(&mut self.draft);
        }
        if entry.name.is_empty() {
            self.context.name.clone_into(&mut entry.name);
        }
        commands.extend(self.store(entry));
        self.leave_profile(commands);
    }

    fn remove_profile(&mut self, commands: &mut Vec<Command>) {
        if let Some(mut entry) = self.saved.clone() {
            without_profile(&mut entry);
            without_profile(&mut self.draft);
            if entry.is_empty() {
                self.saved = None;
                commands.push(Command::Remove(self.device.clone(), self.port.clone()));
            } else {
                commands.extend(self.store(entry));
            }
        }
        self.leave_profile(commands);
    }

    /// Leave: a sound stops, the preview ends, nothing more is saved.
    pub(crate) fn close(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        commands.push(Command::Preview(None));
        commands.push(Command::Close);
        commands
    }

    // ---- the user's word --------------------------------------------------------------------

    /// What the user pressed.
    pub(crate) fn act(&mut self, action: OcAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            OcAction::Close => return self.close(),
            OcAction::Escape => {
                if self.is_live() {
                    return self.stop_sound();
                }
                return self.close();
            }
            OcAction::Stop => return self.stop_sound(),
            OcAction::ChannelCheck(on) => {
                if let Some(mut entry) = self.saved.clone() {
                    entry.speakers_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::Profile(on) => {
                if let Some(mut entry) = self.saved.clone() {
                    entry.profile_on = on;
                    // The channel check saves its draft whole: it keeps the switch too.
                    self.draft.profile_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::Remove => {
                commands.extend(self.stop_sound());
                self.saved = None;
                self.draft = fresh_draft(&self.device, &self.port, None, &self.context.name);
                commands.push(Command::Preview(None));
                commands.push(Command::Remove(self.device.clone(), self.port.clone()));
            }
            OcAction::RemoveOther(index) => {
                if let Some(entry) = self.others().get(index) {
                    commands.push(Command::Remove(entry.device.clone(), entry.port.clone()));
                }
            }
            OcAction::Begin => {
                if !self.layout.is_empty() && !self.context.original_sound {
                    self.go(OcPage::Listening, &mut commands);
                }
            }
            OcAction::Listen(listener) => {
                self.listener = Some(listener);
                // A new answer is a new start: the step is the first one's again.
                self.step = 0;
                self.go(OcPage::Sides, &mut commands);
                commands.push(self.preview());
            }
            OcAction::Play(channel) => {
                if channel < self.layout.len() {
                    self.current = Some(channel);
                    self.message = None;
                    commands.extend(self.play(ProbeSound::Channel(channel as u8), now));
                }
            }
            OcAction::PlayFront => commands.extend(self.play(ProbeSound::Front, now)),
            OcAction::Louder => {
                if self.can_louder() {
                    self.step += 1;
                    if let Some(sent) = self.sent {
                        commands.extend(self.play(sent.sound, now));
                    }
                }
            }
            OcAction::Answer(heard) => commands.extend(self.answer(heard, now)),
            OcAction::Swap => {
                self.draft.swap_front = !self.draft.swap_front;
                self.offer_swap = false;
                self.message = None;
                // The answers were the swapped sides': the user hears the sides again.
                self.heard.iter_mut().for_each(|heard| *heard = None);
                commands.push(self.preview());
            }
            OcAction::PlayPhase => {
                if let Some(invert) = self.right_front() {
                    self.phase.inverted_first = self.coin();
                    self.phase.played = false;
                    let sound = ProbeSound::Phase {
                        invert,
                        inverted_first: self.phase.inverted_first,
                    };
                    commands.extend(self.play(sound, now));
                }
            }
            OcAction::Pick(pick) => commands.extend(self.pick(pick)),
            OcAction::PlayWithout | OcAction::PlayWith => {
                let with = action == OcAction::PlayWith;
                self.set_correction(with);
                commands.push(self.preview());
                commands.extend(self.play(ProbeSound::Front, now));
            }
            OcAction::UseCorrection => {
                if self.phase.offer {
                    self.set_correction(true);
                    self.phase.used = true;
                    commands.push(self.preview());
                    self.go(OcPage::Middle, &mut commands);
                }
            }
            OcAction::Centre(db) => {
                // The knob is where the sound goes, as on every balance control: to the right, the
                // left speaker is lowered, and to the left the right one.
                let db = db.clamp(-CENTRE_RANGE_DB, CENTRE_RANGE_DB);
                self.set_level(Position::FrontLeft, (-db).min(0.0));
                self.set_level(Position::FrontRight, db.min(0.0));
                self.message = (db.abs() >= CENTRE_RANGE_DB).then_some(Message::LargeDifference);
                commands.push(self.preview());
            }
            OcAction::Level(channel, db) => {
                if let Some(Some(position)) = self.layout.positions().get(channel).copied() {
                    let range = position.level_range();
                    self.set_level(position, db.clamp(*range.start(), *range.end()));
                    commands.push(self.preview());
                }
            }
            OcAction::SocketTick(ticked) => self.socket_ticked = ticked,
            OcAction::Next => self.next(&mut commands),
            OcAction::Back if self.page == OcPage::Profile => self.leave_profile(&mut commands),
            OcAction::Back => self.back(&mut commands),
            OcAction::Save => commands.extend(self.save()),
            OcAction::OpenProfile => {
                if self.page == OcPage::Start {
                    self.open_profile(&mut commands);
                }
            }
            OcAction::OpenAutoEq => commands.push(Command::OpenLink(AUTOEQ)),
            // The shell runs the file picker and hands the file to [`Self::import`].
            OcAction::ChooseFile => {}
            OcAction::Compare(held) => {
                if self.page == OcPage::Profile && self.profile.is_some() && held != self.comparing
                {
                    self.comparing = held;
                    commands.extend(self.profile_preview());
                }
            }
            OcAction::SaveProfile => {
                if self.page == OcPage::Profile {
                    self.save_profile(&mut commands);
                }
            }
            OcAction::RemoveProfile => {
                if self.page == OcPage::Profile {
                    self.remove_profile(&mut commands);
                }
            }
        }
        commands
    }

    fn go(&mut self, page: OcPage, commands: &mut Vec<Command>) {
        // Another page ends a sound (design §4.4).
        commands.extend(self.stop_sound());
        self.page = page;
        self.message = None;
        self.current = None;
    }

    fn next(&mut self, commands: &mut Vec<Command>) {
        let page = match self.page {
            OcPage::Start => OcPage::Listening,
            OcPage::Listening => OcPage::Sides,
            OcPage::Sides if !self.sides_settled() => return,
            OcPage::Sides if self.mono => OcPage::Done,
            OcPage::Sides if self.phase_applies() => OcPage::Phase,
            OcPage::Sides | OcPage::Phase => OcPage::Middle,
            OcPage::Middle | OcPage::Done => OcPage::Done,
            OcPage::Profile => return,
        };
        self.leave_phase(page);
        self.go(page, commands);
    }

    fn back(&mut self, commands: &mut Vec<Command>) {
        let page = match self.page {
            OcPage::Start | OcPage::Listening | OcPage::Profile => OcPage::Start,
            OcPage::Sides => OcPage::Listening,
            OcPage::Phase => OcPage::Sides,
            OcPage::Middle if self.phase_applies() => OcPage::Phase,
            OcPage::Middle => OcPage::Sides,
            OcPage::Done if self.mono => OcPage::Sides,
            OcPage::Done => OcPage::Middle,
        };
        self.leave_phase(page);
        self.go(page, commands);
    }

    /// Onto the phase page: its rounds start afresh from the polarity there is. Off it without
    /// "Use the correction": that polarity again, whatever was played meanwhile.
    fn leave_phase(&mut self, page: OcPage) {
        if self.page == OcPage::Phase && !self.phase.used {
            self.draft.invert.clone_from(&self.phase.before);
        }
        if page == OcPage::Phase {
            self.phase = PhaseRounds {
                before: self.draft.invert.clone(),
                ..PhaseRounds::default()
            };
        }
    }

    /// The answer for the channel played last (design §4.2, §5.2). Only once its sound has started:
    /// an answer to a sound still waiting for a sleeping device, or one that could not be played,
    /// is no answer, and "I hear nothing" climbs no step on a sound nobody heard.
    fn answer(&mut self, heard: Heard, now: Instant) -> Vec<Command> {
        let Some(channel) = self.current.filter(|_| self.answerable()) else {
            return Vec::new();
        };
        if heard == Heard::Nothing {
            // One step louder, the same channel, until the last step.
            if self.slider_limits {
                self.message = Some(Message::TurnUp);
            } else if self.can_louder() {
                self.step += 1;
                return self.play(ProbeSound::Channel(channel as u8), now);
            } else {
                self.message = Some(Message::Silent {
                    subwoofer: self.position(channel) == Some(Position::Lfe),
                });
            }
            // Nothing is saved from it.
            if let Some(slot) = self.heard.get_mut(channel) {
                *slot = Some(Heard::Nothing);
            }
            return Vec::new();
        }
        if let Some(slot) = self.heard.get_mut(channel) {
            *slot = Some(heard);
        }
        self.message = None;
        self.offer_swap = false;
        self.mono = false;
        if let Some((left, right)) = self.layout.front_pair() {
            match (self.heard[left], self.heard[right]) {
                (Some(Heard::Left), Some(Heard::Right)) => {}
                (Some(Heard::Right), Some(Heard::Left)) => {
                    self.offer_swap = true;
                    self.message = Some(Message::Swapped);
                }
                (Some(Heard::Middle), Some(Heard::Middle)) => self.mono = true,
                (Some(a), Some(b)) if a != Heard::Nothing && b != Heard::Nothing => {
                    // Contradictory: try again, nothing changes.
                    self.message = Some(Message::DoNotMatch);
                    self.heard[left] = None;
                    self.heard[right] = None;
                }
                _ => {}
            }
        }
        Vec::new()
    }

    /// The phase page's answer (design §5.2): a first pick of the normal sound, or "No
    /// difference", ends the page without a change; only [`PHASE_ROUNDS`] picks of the inverted
    /// one out of as many lead on to the correction.
    fn pick(&mut self, pick: Pick) -> Vec<Command> {
        if !self.phase.played || self.phase.offer {
            return Vec::new();
        }
        self.phase.played = false;
        let inverted = match pick {
            Pick::First => self.phase.inverted_first,
            Pick::Second => !self.phase.inverted_first,
            Pick::NoDifference => false,
        };
        let mut commands = Vec::new();
        if inverted {
            self.phase.inverted_picks += 1;
            if self.phase.inverted_picks >= PHASE_ROUNDS {
                self.phase.offer = true;
            }
        } else {
            self.leave_phase(OcPage::Middle);
            self.go(OcPage::Middle, &mut commands);
        }
        commands
    }

    fn save(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        if self.context.ask_socket && self.changes_polarity_or_sides() && !self.socket_ticked {
            return commands;
        }
        let mut entry = self.draft.clone();
        entry.speakers_on = true;
        if self.saved.is_none() && !has_speakers(&entry) && entry.filters.is_empty() {
            // Nothing found and nothing there: no entry.
            commands.push(Command::Preview(None));
            commands.push(Command::Close);
            return commands;
        }
        let others = self
            .context
            .table
            .iter()
            .filter(|known| !known.is_for(&self.device, &self.port))
            .count();
        if others >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return commands;
        }
        commands.extend(self.store(entry));
        commands.push(Command::Preview(None));
        commands.push(Command::Close);
        commands
    }

    /// Keep `entry` for the device: saved at once (the start page's switches, the end's Save).
    fn store(&mut self, entry: OutputCalibration) -> Vec<Command> {
        self.saved = Some(entry.clone());
        vec![Command::Save(entry)]
    }

    fn play(&mut self, sound: ProbeSound, now: Instant) -> Vec<Command> {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.sent = Some(Sent {
            generation: self.generation,
            sound,
            at: now,
            started: false,
            over: false,
        });
        let listening = match self.listener {
            Some(Listener::SeparateSpeakers | Listener::BuiltIn) => Listening::Speakers,
            Some(Listener::Headphones) | None => Listening::Headphones,
        };
        vec![Command::Play(ProbeRequest {
            generation: self.generation,
            device: self.device.clone(),
            port: self.port.clone(),
            sound,
            listening,
            step: self.step.min(self.last_step()),
        })]
    }

    fn stop_sound(&mut self) -> Vec<Command> {
        match self.sent.as_mut() {
            Some(sent) if !sent.over => {
                sent.over = true;
                vec![Command::Stop]
            }
            _ => Vec::new(),
        }
    }

    /// The last step "Louder" may take (design §4.1): fewer for headphones with a leveller.
    fn last_step(&self) -> u8 {
        let listening = match self.listener {
            Some(Listener::SeparateSpeakers | Listener::BuiltIn) => {
                crossfx_dsp::probe::Listening::Speakers
            }
            _ => crossfx_dsp::probe::Listening::Headphones,
        };
        let last = listening.last_step();
        if listening == crossfx_dsp::probe::Listening::Headphones && self.context.leveller {
            last.min(1)
        } else {
            last
        }
    }

    /// "Louder" can do something: the last sound has started (not one still waiting, nor one that
    /// could not be played or was muted: that one is played again at its step), and neither the
    /// slider nor the last step is the limit.
    fn can_louder(&self) -> bool {
        self.sent.is_some_and(|sent| sent.started)
            && !self.slider_limits
            && self.step < self.last_step()
    }

    /// The channel played last can be answered: its sound has started.
    fn answerable(&self) -> bool {
        self.current.is_some_and(|channel| {
            self.sent.is_some_and(|sent| {
                sent.started && sent.sound == ProbeSound::Channel(channel as u8)
            })
        })
    }

    fn position(&self, channel: usize) -> Option<Position> {
        self.layout.positions().get(channel).copied().flatten()
    }

    fn right_front(&self) -> Option<u8> {
        self.layout
            .front_pair()
            .and_then(|(_, right)| u8::try_from(right).ok())
    }

    /// The front pair's answers agree, or there is none to answer.
    fn sides_settled(&self) -> bool {
        match self.layout.front_pair() {
            Some((left, right)) => {
                let pair = (self.heard[left], self.heard[right]);
                matches!(
                    pair,
                    (Some(Heard::Left), Some(Heard::Right))
                        | (Some(Heard::Middle), Some(Heard::Middle))
                )
            }
            None => true,
        }
    }

    /// The phase page is for separate stereo speakers only.
    fn phase_applies(&self) -> bool {
        self.listener == Some(Listener::SeparateSpeakers)
            && !self.mono
            && self.layout.front_pair().is_some()
    }

    /// The polarity the phase page found, with the right speaker turned when `on`.
    fn set_correction(&mut self, on: bool) {
        let name = Position::FrontRight.name();
        let mut invert = self.phase.before.clone();
        if on {
            if invert.iter().any(|known| known == name) {
                invert.retain(|known| known != name);
            } else {
                invert.push(name.to_owned());
            }
        }
        self.draft.invert = invert;
    }

    fn set_level(&mut self, position: Position, db: f32) {
        let key = position.name().to_owned();
        if db.abs() < f32::EPSILON {
            self.draft.levels_db.remove(&key);
        } else {
            self.draft.levels_db.insert(key, db);
        }
    }

    fn changes_polarity_or_sides(&self) -> bool {
        self.draft.swap_front || !self.draft.invert.is_empty()
    }

    fn preview(&self) -> Command {
        let mut entry = self.draft.clone();
        entry.speakers_on = true;
        Command::Preview(Some(entry))
    }

    fn others(&self) -> Vec<&OutputCalibration> {
        self.context
            .table
            .iter()
            .filter(|entry| !entry.is_for(&self.device, &self.port))
            .collect()
    }

    /// A fair coin for the phase page's order (xorshift; no crate needed, nothing secret).
    fn coin(&mut self) -> bool {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.random = x;
        x & 1 == 1
    }

    #[cfg(test)]
    pub(crate) fn set_seed(&mut self, seed: u64) {
        self.random = seed.max(1);
    }

    #[cfg(test)]
    pub(crate) const fn page(&self) -> OcPage {
        self.page
    }

    #[cfg(test)]
    pub(crate) const fn draft(&self) -> &OutputCalibration {
        &self.draft
    }

    #[cfg(test)]
    pub(crate) const fn step(&self) -> u8 {
        self.step
    }

    #[cfg(test)]
    pub(crate) const fn phase_offered(&self) -> bool {
        self.phase.offer
    }

    /// The inverted sound of the pair played last came first.
    #[cfg(test)]
    pub(crate) const fn inverted_first(&self) -> bool {
        self.phase.inverted_first
    }

    // ---- the view ---------------------------------------------------------------------------

    /// What the window draws.
    pub(crate) fn view(&self) -> OutputCalibrationView {
        let channels = self
            .layout
            .positions()
            .iter()
            .enumerate()
            .map(|(index, position)| {
                let level = position
                    .and_then(|position| self.draft.levels_db.get(position.name()).copied())
                    .unwrap_or(0.0);
                ChannelRow {
                    label: channel_label(position.map(Position::name), index),
                    heard: self.heard.get(index).copied().flatten(),
                    level_db: level,
                    lowest_db: position.map_or(-12.0, |position| *position.level_range().start()),
                    front: matches!(position, Some(Position::FrontLeft | Position::FrontRight)),
                    adjustable: position.is_some(),
                }
            })
            .collect();
        let left = self.level(Position::FrontLeft);
        let right = self.level(Position::FrontRight);
        let can_next = match self.page {
            OcPage::Start => !self.layout.is_empty() && !self.context.original_sound,
            OcPage::Sides => self.sides_settled(),
            OcPage::Done => {
                !(self.context.ask_socket && self.changes_polarity_or_sides()) || self.socket_ticked
            }
            _ => true,
        };
        OutputCalibrationView {
            device: self.context.name.clone(),
            page: self.page,
            saved: match self.page {
                OcPage::Done => self.draft_summary(),
                _ => self.saved.as_ref().and_then(summary),
            },
            saved_off: self.page != OcPage::Done
                && self
                    .saved
                    .as_ref()
                    .is_some_and(|entry| summary(entry).is_none()),
            channel_check: self
                .saved
                .as_ref()
                .filter(|entry| has_speakers(entry))
                .map(|entry| entry.speakers_on),
            profile: self
                .saved
                .as_ref()
                .filter(|entry| !entry.filters.is_empty())
                .map(|entry| entry.profile_on),
            others: self
                .others()
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
            notes: self.notes(),
            suggested: suggested(&self.context.form_factor),
            channels,
            current: self.current,
            playing: self.is_live(),
            can_louder: self.can_louder(),
            answerable: self.answerable(),
            message: self.message.map(message_text),
            offer_swap: self.offer_swap,
            phase_answerable: self.phase.played,
            phase_offer: self.phase.offer,
            centre_db: if left < 0.0 { -left } else { right },
            // One speaker by the answers, or a device of one channel.
            mono: self.mono || self.layout.len() == 1,
            sides_known: self.layout.front_pair().is_some(),
            socket_shared: self.context.ask_socket,
            speakers: matches!(
                self.listener,
                Some(Listener::SeparateSpeakers | Listener::BuiltIn)
            ),
            socket_tick: (self.page == OcPage::Done
                && self.context.ask_socket
                && self.changes_polarity_or_sides())
            .then_some(self.socket_ticked),
            can_next,
            profile_page: (self.page == OcPage::Profile).then(|| self.profile_view()),
        }
    }

    fn profile_view(&self) -> ProfileView {
        let saved = self
            .saved
            .as_ref()
            .is_some_and(|entry| !entry.filters.is_empty());
        let mut view = ProfileView {
            comparing: self.comparing,
            saved,
            speakers_too: self.context.ask_socket,
            note: self.context.original_sound.then(|| tr(ORIGINAL_SOUND)),
            ..ProfileView::default()
        };
        if let Some(draft) = &self.profile {
            view.name.clone_from(&draft.name);
            view.curve.clone_from(&draft.curve);
            view.louder_db = draft.quieter_db;
            view.changed = !self.saved.as_ref().is_some_and(|entry| draft.is_in(entry));
        }
        view
    }

    fn level(&self, position: Position) -> f32 {
        self.draft
            .levels_db
            .get(position.name())
            .copied()
            .unwrap_or(0.0)
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.context.original_sound {
            notes.push(tr(ORIGINAL_SOUND));
        }
        if let Some(product) = &self.context.processed_by {
            notes.push(tr_args(PROCESSED_BY, &[product]));
        }
        if self.context.balance_off_centre {
            notes.push(tr(BALANCE_OFF_CENTRE));
        }
        notes
    }

    /// What the check will save, in words; `None` when it changes nothing.
    fn draft_summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.draft.swap_front {
            parts.push(tr(SIDES_SWAPPED));
        }
        for key in &self.draft.invert {
            let index = Position::parse(key).and_then(|position| self.layout.index_of(position));
            let label = channel_label(Some(key), index.unwrap_or(0));
            parts.push(tr_args(POLARITY_CORRECTED, &[&label]));
        }
        for (key, db) in &self.draft.levels_db {
            let index = Position::parse(key).and_then(|position| self.layout.index_of(position));
            let label = channel_label(Some(key), index.unwrap_or(0));
            parts.push(format!("{label}: {}", decibels(*db)));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// The entry for the device as the window starts it: the saved one's speakers part, or none.
fn fresh_draft(
    device: &str,
    port: &str,
    saved: Option<&OutputCalibration>,
    name: &str,
) -> OutputCalibration {
    let mut draft = saved
        .cloned()
        .unwrap_or_else(|| OutputCalibration::new(device, port));
    if draft.name.is_empty() {
        name.clone_into(&mut draft.name);
    }
    draft
}

/// What is saved for a device, in the window's words; `None` for nothing that plays.
fn summary(entry: &OutputCalibration) -> Option<String> {
    let mut parts = Vec::new();
    if entry.speakers_on && entry.speaker_spec().ok().flatten().is_some() && has_speakers(entry) {
        parts.push(tr(CHANNEL_CHECK));
    }
    if entry.profile_on && !entry.filters.is_empty() {
        let profile = if entry.profile.is_empty() {
            tr(HEADPHONE_PROFILE)
        } else {
            format!("{}: {}", tr(HEADPHONE_PROFILE), entry.profile)
        };
        parts.push(profile);
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Whether `entry` keeps anything of the speakers: a swap, a polarity, a level.
fn has_speakers(entry: &OutputCalibration) -> bool {
    entry.swap_front || !entry.invert.is_empty() || !entry.levels_db.is_empty()
}

/// What Settings ▸ Audio's button says of the device in its tooltip: what plays, that what is
/// saved is switched off, or that nothing is.
pub(crate) fn tooltip(table: &[OutputCalibration], device: &str, port: &str) -> String {
    match crossfx_core::calibration::find(table, device, port) {
        Some(entry) => summary(entry).unwrap_or_else(|| tr(SAVED_OFF)),
        None => tr(NOTHING_SAVED),
    }
}

/// The listener a device's own type suggests: an outline, never a choice (design §5.2).
fn suggested(form_factor: &str) -> Option<Listener> {
    let kind = form_factor.to_ascii_lowercase();
    (kind.contains("headphone") || kind.contains("headset")).then_some(Listener::Headphones)
}

fn message_text(message: Message) -> String {
    match message {
        Message::TurnUp => tr(TURN_UP),
        Message::Silent { subwoofer: false } => tr(SEEMS_SILENT),
        Message::Silent { subwoofer: true } => {
            format!("{} {}", tr(SEEMS_SILENT), tr(NO_SUBWOOFER))
        }
        Message::Swapped => tr(SWAPPED),
        Message::DoNotMatch => tr(DO_NOT_MATCH),
        Message::Muted => tr(SOUND_MUTED),
        Message::AboveFull => tr(ABOVE_FULL),
        Message::CouldNotPlay => tr(COULD_NOT_PLAY),
        Message::TooMany => tr(TOO_MANY),
        Message::LargeDifference => tr(LARGE_DIFFERENCE),
        Message::Profile(problem) => match problem {
            ProfileProblem::File(Refusal::Line(line)) => {
                tr_args(LINE_NOT_SUPPORTED, &[&line.to_string()])
            }
            ProfileProblem::File(Refusal::GraphicEq) => tr(GRAPHIC_EQ),
            ProfileProblem::File(Refusal::TooManyFilters) => tr_args(
                TOO_MANY_FILTERS,
                &[&crossfx_core::calibration::MOST_FILTERS.to_string()],
            ),
            ProfileProblem::File(Refusal::NotAProfile) => tr(NOT_A_PROFILE),
            ProfileProblem::LowersTooMuch => tr(LOWERS_TOO_MUCH),
            ProfileProblem::Unreadable => tr(COULD_NOT_READ),
        },
    }
}

/// A seed for the phase page's coin from the clock: different at each opening.
fn seed(now: Instant) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let elapsed = now.elapsed().subsec_nanos();
    (u64::from(nanos) ^ (u64::from(std::process::id()) << 32) ^ u64::from(elapsed)) | 1
}

#[cfg(test)]
mod tests;
