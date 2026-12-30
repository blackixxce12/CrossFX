//! What the two pages of the tuning by ear share in the window ([`super::sweep`], [`super::tone`]):
//! when they can play, how what they find goes into the device's entry beside everything else that
//! is there, and what becomes of a preview nobody listens to.
//!
//! **Two parts, each on its own.** The sweep's filters and the tonal balance's are saved, switched
//! and removed separately ([`Part`]); whatever else is saved, in this window or by the channel
//! check's draft, leaves both as they are ([`copy_tuning`]).
//!
//! **Together they are one profile** in the engine, and one that raises too much plays nothing. So
//! the part being made is turned down until it fits beside the other one ([`share_beside`]), the
//! other also counted while it is switched off: its switch must not silence both.
//!
//! What is found says something of a person's hearing and taste: the pages' states print themselves
//! without it, and nothing here logs.

use std::time::Instant;

use crossfx_core::calibration::{
    FilterKind, MOST_ENTRIES, OutputCalibration, ProbeReport, ProfileFilter,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_dsp::correction::LOWEST_RUNNING_RATE;
use crossfx_dsp::tuning;
use crossfx_ui::dialogs::output_calibration::{
    EFFECT_OUTDATED, Listener, OcPage, POWER_OFF, PROCESSED_BY, SWEEP, TONAL_BALANCE, TURN_UP,
};

use super::{Command, Message, Wizard, fresh_draft};

/// One of the two parts of the tuning by ear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Sweep,
    Tone,
}

impl Part {
    const fn other(self) -> Self {
        match self {
            Self::Sweep => Self::Tone,
            Self::Tone => Self::Sweep,
        }
    }

    const fn keys(self) -> [&'static str; 2] {
        match self {
            Self::Sweep => ["sweep_on", "sweep_filters"],
            Self::Tone => ["tone_on", "tone_filters"],
        }
    }

    fn texts(self, entry: &OutputCalibration) -> &[String] {
        match self {
            Self::Sweep => &entry.sweep_filters,
            Self::Tone => &entry.tone_filters,
        }
    }

    pub(super) fn is_saved(self, entry: &OutputCalibration) -> bool {
        !self.texts(entry).is_empty()
    }

    const fn is_on(self, entry: &OutputCalibration) -> bool {
        match self {
            Self::Sweep => entry.sweep_on,
            Self::Tone => entry.tone_on,
        }
    }

    const fn switch(self, entry: &mut OutputCalibration, on: bool) {
        match self {
            Self::Sweep => entry.sweep_on = on,
            Self::Tone => entry.tone_on = on,
        }
    }

    /// `entry` with `filters` for this part, switched on unless there are none.
    pub(super) fn put(self, entry: &mut OutputCalibration, filters: &[ProfileFilter]) {
        let texts = filters.iter().map(ProfileFilter::text).collect();
        match self {
            Self::Sweep => entry.sweep_filters = texts,
            Self::Tone => entry.tone_filters = texts,
        }
        self.switch(entry, !filters.is_empty());
        // One of its keys that could not be read keeps the whole part silent, and this is made anew.
        for key in self.keys() {
            entry.extra.remove(key);
        }
    }

    /// The filters `entry` has for this part, switched on or not; none when they are damaged, as
    /// in the engine.
    pub(super) fn filters(self, entry: &OutputCalibration) -> Vec<ProfileFilter> {
        let mut entry = entry.clone();
        self.switch(&mut entry, true);
        self.playing(&entry)
    }

    /// The filters that play of it.
    pub(super) fn playing(self, entry: &OutputCalibration) -> Vec<ProfileFilter> {
        match self {
            Self::Sweep => entry.sweep_part(),
            Self::Tone => entry.tone_part(),
        }
        .unwrap_or_default()
    }

    fn name(self) -> String {
        tr(match self {
            Self::Sweep => SWEEP,
            Self::Tone => TONAL_BALANCE,
        })
    }
}

/// `to` with both parts of `from`.
pub(super) fn copy_tuning(from: &OutputCalibration, to: &mut OutputCalibration) {
    to.sweep_on = from.sweep_on;
    to.sweep_filters.clone_from(&from.sweep_filters);
    to.tone_on = from.tone_on;
    to.tone_filters.clone_from(&from.tone_filters);
    to.tuning_preamp_db = 0.0;
    to.tuning_loudness_db = None;
}

/// The parts of `entry` that play, in the window's words. Never a number.
pub(super) fn summary(entry: &OutputCalibration) -> Vec<String> {
    [Part::Sweep, Part::Tone]
        .into_iter()
        .filter(|part| {
            let filters = part.playing(entry);
            filters.iter().any(|filter| filter.gain_db != 0.0)
        })
        .map(Part::name)
        .collect()
}

/// `filters` with `share` of their gains.
pub(super) fn scaled(mut filters: Vec<ProfileFilter>, share: f64) -> Vec<ProfileFilter> {
    if share < 1.0 {
        for filter in &mut filters {
            filter.gain_db = (f64::from(filter.gain_db) * share) as f32;
        }
    }
    filters
}

/// The share of their gains with which `filters` fit beside `kept`, which stay as they are: 1
/// nearly always. `filters` can play alone.
pub(super) fn share_beside(kept: &[ProfileFilter], filters: &[ProfileFilter]) -> f64 {
    const STEPS: u8 = 16;
    // A cut takes nothing from the headroom: with nothing else there, there is nothing to look for,
    // and the search is a slow one.
    let raises: Vec<ProfileFilter> = (kept.iter().copied())
        .filter(|filter| filter.gain_db > 0.0 || filter.kind != FilterKind::Peak)
        .collect();
    if raises.is_empty() {
        return 1.0;
    }
    (1..=STEPS)
        .rev()
        .map(|step| f64::from(step) / f64::from(STEPS))
        .find(|&share| {
            let mut both = raises.clone();
            both.extend(scaled(filters.to_vec(), share));
            tuning::is_designable(&both)
        })
        // What is kept cannot play at all, a file edited by hand: that is for its own page.
        .unwrap_or(1.0)
}

/// The curve of `filters` for a page, `(Hz, dB)`, without their preamp.
pub(super) fn curve(filters: &[ProfileFilter]) -> Vec<(f32, f32)> {
    const POINTS: usize = 160;
    if filters.is_empty() {
        return Vec::new();
    }
    (0..POINTS)
        .map(|point| {
            let hz = 20.0 * 1000.0_f64.powf(point as f64 / (POINTS - 1) as f64);
            (hz as f32, tuning::response_db(filters, hz) as f32)
        })
        .collect()
}

impl Wizard {
    /// Whether the ways to the two pages are shown: where there is a left and a right to listen to,
    /// at a rate the tuning plays at.
    pub(super) fn tuning_offered(&self) -> bool {
        self.layout.front_pair().is_some() && self.hearing_rate() >= LOWEST_RUNNING_RATE
    }

    /// Why neither page can play now, in the window's words.
    pub(super) fn no_tuning(&self) -> Option<String> {
        self.no_tones().or_else(|| {
            if self.context.tuning_outdated {
                Some(tr(EFFECT_OUTDATED))
            } else if self.context.effects_off {
                Some(tr(POWER_OFF))
            } else {
                None
            }
        })
    }

    /// Who listens, as far as this window was told on any of its pages for headphones.
    pub(super) fn tuning_listener(&self) -> Option<Listener> {
        (self.listener)
            .or(self.sweep.listener)
            .or(self.tone.listener)
    }

    /// What the pages say of the device besides their message.
    pub(super) fn tuning_note(&self) -> Option<String> {
        // At the last step the limit is that one, and the effect cannot tell the two apart.
        let turned_down = self.slider_limits && self.step < self.last_step();
        if self.page == OcPage::Sweep && self.is_live() && turned_down {
            return Some(tr(TURN_UP));
        }
        (self.context.processed_by.as_ref())
            .filter(|product| !product.is_empty() && !self.context.leveller)
            .map(|product| tr_args(PROCESSED_BY, &[product]))
    }

    pub(super) fn tuning_message(&self) -> Option<String> {
        let message = self.message.map(super::message_text);
        message.or_else(|| self.no_tuning())
    }

    /// The device's saved entry, or a new one.
    pub(super) fn tuning_base(&self) -> OutputCalibration {
        (self.saved.clone())
            .unwrap_or_else(|| fresh_draft(&self.device, &self.port, None, &self.context.name))
    }

    /// The filters `part` has beside it in the device's entry, switched on or not.
    pub(super) fn beside(&self, part: Part) -> Vec<ProfileFilter> {
        (self.saved.as_ref()).map_or_else(Vec::new, |entry| part.other().filters(entry))
    }

    /// Save `filters` as `part`, everything else of the entry kept. Whether it was: not beside too
    /// many other devices.
    pub(super) fn save_part(
        &mut self,
        part: Part,
        filters: &[ProfileFilter],
        commands: &mut Vec<Command>,
    ) -> bool {
        if self.saved.is_none() && self.others().len() >= MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return false;
        }
        let mut entry = self.tuning_base();
        part.put(&mut entry, filters);
        if entry.name.is_empty() {
            self.context.name.clone_into(&mut entry.name);
        }
        commands.extend(self.store(entry));
        true
    }

    /// Drop the saved `part`; the entry goes with it when there is nothing else in it.
    pub(super) fn remove_part(&mut self, part: Part, commands: &mut Vec<Command>) {
        if let Some(mut entry) = self.saved.clone() {
            part.put(&mut entry, &[]);
            commands.extend(self.store(entry));
        }
    }

    /// The start page's switch of `part`.
    pub(super) fn switch_part(&mut self, part: Part, on: bool) -> Vec<Command> {
        match self.saved.clone() {
            Some(mut entry) if part.is_saved(&entry) => {
                part.switch(&mut entry, on);
                self.store(entry)
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn part_switch(&self, part: Part) -> Option<bool> {
        let entry = self.saved.as_ref()?;
        part.is_saved(entry).then(|| part.is_on(entry))
    }

    // ---- a preview nobody listens to ---------------------------------------------------------

    const fn on_a_tuning_page(&self) -> bool {
        matches!(self.page, OcPage::Sweep | OcPage::Tone)
    }

    /// The window went out of sight, or the sound changed under it: what is saved plays until the
    /// page is looked at again ([`Self::tuning_tick`]). Whether one of the two pages is open.
    pub(super) const fn rest_tuning(&mut self) -> bool {
        self.tuning_rests = self.on_a_tuning_page();
        self.tuning_rests
    }

    /// Every tick while the window is open: the page's own, and its preview again once it is back
    /// in sight and can be heard.
    pub(super) fn tuning_tick(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        if !self.on_a_tuning_page() {
            return commands;
        }
        if self.page == OcPage::Sweep {
            commands.extend(self.sweep_tick(report, now));
        }
        if self.tuning_rests && !self.context.hidden && self.no_tuning().is_none() {
            commands.extend(if self.page == OcPage::Sweep {
                self.sweep_preview()
            } else {
                self.tone_preview()
            });
        }
        commands
    }
}
