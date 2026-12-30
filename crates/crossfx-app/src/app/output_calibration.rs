//! The calibration window for speakers and headphones (AGENTS.md 3.13): the controller's side.
//!
//! The state machine is `crate::output_calibration`; here it is opened for the device the output
//! lane plays on, told what it needs ([`Context`]), driven with the output lane's meters on every
//! poll, and what it asks for is carried out: test sounds and stops to the engine, the preview,
//! and the table of calibrations in the settings, which the engine gets whole.
//!
//! The window goes when the device or port under it changes: the step and the answers were that
//! device's (design §4.1). A sound stops when the power or the sound mode changes, and when the
//! system goes to sleep.

use std::time::Instant;

use super::App;
use crate::output_calibration::{Command, Context, MicOption, Wizard, refit_hearing, tooltip};
use crossfx_core::calibration::{Compare, OutputCalibration, ProbeRefusal, ProbeVolume};
use crossfx_core::enhancers::{OutputFacts, ShownKind};
use crossfx_core::messages::{DspCompat, Meters, UiToAudio};
use crossfx_core::{DeviceDirection, SpectrumFrame};
use crossfx_ui::dialogs::output_calibration::{OcAction, OutputCalibrationView};

impl App {
    /// Settings ▸ Audio ▸ "Calibrate…": open the window for the device and port the output lane
    /// plays on. Returns whether it is open — not while the lane plays on none, when the button
    /// is grey.
    pub fn open_output_calibration(&mut self) -> bool {
        self.open_output_calibration_at(Instant::now())
    }

    pub(crate) fn open_output_calibration_at(&mut self, now: Instant) -> bool {
        if self.output_calibration.is_some() {
            return true;
        }
        let Some((device, port)) = self.calibration_place.clone() else {
            return false;
        };
        let layout = self
            .audio_status_for(DeviceDirection::Output)
            .calibration
            .layout;
        let context = self.output_calibration_context(&device);
        self.output_calibration = Some(Wizard::open(&device, &port, layout, context, now));
        self.show_headphone_list();
        self.calibration_sound_state = self.sound_state();
        true
    }

    /// Whether the window is open.
    #[must_use]
    pub const fn output_calibration_open(&self) -> bool {
        self.output_calibration.is_some()
    }

    /// Whether a test sound is asked for or plays: the window redraws at the frame rate.
    #[must_use]
    pub fn output_calibration_is_live(&self) -> bool {
        self.output_calibration
            .as_ref()
            .is_some_and(Wizard::is_live)
    }

    /// What the window draws now.
    #[must_use]
    pub fn output_calibration_view(&self) -> Option<OutputCalibrationView> {
        self.output_calibration.as_ref().map(Wizard::view)
    }

    /// What the user pressed in the window.
    pub fn handle_output_calibration(&mut self, action: OcAction) {
        self.output_calibration_action_at(action, Instant::now());
    }

    pub(crate) fn output_calibration_action_at(&mut self, action: OcAction, now: Instant) {
        let Some(wizard) = self.output_calibration.as_mut() else {
            return;
        };
        let commands = wizard.act(action, now);
        self.carry_out_output_calibration(commands);
    }

    /// Close the window: a sound stops, the preview ends, nothing more is saved. The window going
    /// away, CrossFX quitting.
    pub fn cancel_output_calibration(&mut self) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.close();
            self.carry_out_output_calibration(commands);
        }
    }

    /// The window was hidden or minimised: a sound stops (design §4.4).
    pub fn interrupt_output_calibration(&mut self) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.interrupt();
            self.carry_out_output_calibration(commands);
        }
    }

    /// Whether a file dropped on the window, or text pasted into it, goes to the headphone
    /// profile: its page is open.
    #[must_use]
    pub fn output_calibration_takes_profile(&self) -> bool {
        self.output_calibration
            .as_ref()
            .is_some_and(Wizard::takes_profile)
    }

    /// A file chosen, dropped or pasted for the headphone profile: `name` is the file's
    /// (`None` for pasted text), `bytes` what it holds, `None` when it could not be read.
    pub fn import_headphone_profile(&mut self, name: Option<&str>, bytes: Option<&[u8]>) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.import(name, bytes);
            self.carry_out_output_calibration(commands);
        }
    }

    /// The engine would not play a test sound.
    pub(crate) fn output_calibration_refused(&mut self, generation: u32, reason: ProbeRefusal) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            wizard.refused(generation, reason);
        }
    }

    /// The volumes a tone of the hearing check is heard through.
    pub(crate) fn output_calibration_volume(&mut self, volume: &ProbeVolume) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.tone_volume(volume);
            self.carry_out_output_calibration(commands);
        }
    }

    /// The engine refused a measurement request (K5).
    pub(crate) fn output_calibration_measure_refused(
        &mut self,
        generation: u32,
        reason: crossfx_core::calibration::MeasureRefusal,
    ) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.measure_refused(generation, reason);
            self.carry_out_output_calibration(commands);
        }
    }

    /// A measurement finished (K5): its readings update the draft, any further timing group is
    /// sent, and the preview follows.
    pub(crate) fn output_calibration_measured(
        &mut self,
        generation: u32,
        outcome: Result<
            crossfx_core::calibration::MeasureOutcome,
            crossfx_core::calibration::MeasureFault,
        >,
    ) {
        if let Some(wizard) = self.output_calibration.as_mut() {
            let commands = wizard.measured(generation, outcome);
            self.carry_out_output_calibration(commands);
        }
    }

    /// The output lane's place changed: the window, if it was for another, goes.
    pub(crate) fn calibration_place_heard(&mut self, place: Option<(String, String)>) {
        let stays = place.as_ref().is_some_and(|(device, port)| {
            self.output_calibration
                .as_ref()
                .is_some_and(|wizard| wizard.is_for(device, port))
        });
        self.calibration_place = place;
        if !stays {
            self.cancel_output_calibration();
        }
    }

    /// Whether the window listens to what plays: the output lane's meters are looked at several
    /// times a second then, also while no picture of them is drawn.
    #[must_use]
    pub fn output_calibration_listens(&self) -> bool {
        self.output_calibration
            .as_ref()
            .is_some_and(Wizard::listens)
    }

    /// One look at the output lane for an open window, from [`App::poll_audio`].
    pub(crate) fn drive_output_calibration(&mut self, played: &Meters, now: Instant) {
        self.tend_headphone_list();
        if self.output_calibration.is_none() {
            return;
        }
        let sound = self.sound_state();
        let changed = sound != self.calibration_sound_state;
        self.calibration_sound_state = sound;
        let place = self.calibration_place.clone();
        let context = place.map(|(device, _)| self.output_calibration_context(&device));
        let Some(wizard) = self.output_calibration.as_mut() else {
            return;
        };
        if let Some(context) = context {
            wizard.set_context(context);
        }
        let mut commands = wizard.tick(played.probe, now);
        // A lane that fell asleep leaves its last bars standing.
        let bars = if self.state.output_active && played.active {
            played.spectrum
        } else {
            SpectrumFrame::default()
        };
        commands.extend(wizard.listen(&bars, now));
        if changed {
            // The power or the sound mode changed under a test sound: it stops (design §4.4).
            commands.extend(wizard.interrupt());
        }
        self.carry_out_output_calibration(commands);
    }

    /// The pure availability facts for microphone measurement, for `--status` and diagnostics.
    /// Built from the same endpoint/enhancer facts as the wizard's context, never from the
    /// wizard's listener state (unknown here, so the status assumes separate speakers unless the
    /// output's own form factor says headphones/headset, and never claims the built-in-speaker
    /// refusal because only the user's answer can establish that).
    #[must_use]
    pub(crate) fn calibration_measurement_availability(
        &self,
    ) -> crossfx_core::calibration::MeasureAvailability {
        use crossfx_core::calibration::{MeasureAvailability, MeasureMicFacts};
        let params = self.played_params();
        let device = self
            .calibration_place
            .as_ref()
            .map(|(device, _)| device.as_str());
        let listed = device.and_then(|device| {
            self.state
                .devices
                .iter()
                .find(|known| known.direction == DeviceDirection::Output && known.name == device)
        });
        let separate_speakers = listed.is_none_or(|known| {
            let kind = known.form_factor.to_ascii_lowercase();
            !(kind.contains("headphone") || kind.contains("headset"))
        });
        let facts = device.and_then(|device| self.device_effects().facts.as_ref()?.output(device));
        let (processed_by, leveller) = processing_facts(facts);
        let (mics, default_mic) = self.calibration_mics();
        let effective = default_mic
            .as_deref()
            .and_then(|name| mics.iter().find(|mic| mic.name == name))
            .or_else(|| mics.first());
        MeasureAvailability {
            separate_speakers,
            sound_mode_supported: params.compat != DspCompat::Windows,
            effect_outdated: self.apo_effect_outdated(),
            output_busy: self.calibration_place.is_none()
                || self.power_ends_the_lane()
                || self.apo_plays_no_calibration(false),
            muted: params.mute,
            processed_by,
            leveller,
            built_in_speakers: false,
            mic: effective.map(|mic| MeasureMicFacts {
                bluetooth: mic.bluetooth,
                built_in: mic.built_in,
                virtual_node: mic.virtual_node,
                echo_cancel: mic.echo_cancel,
                raw_supported: mic.raw_supported,
            }),
        }
    }

    /// Windows' APO mode with an effect that is too old for the calibration: Windows loaded it
    /// before this version was installed, and keeps it until its audio service restarts. Only what
    /// the effect says now counts; one that is not heard is asked by the first sound.
    pub(crate) fn apo_effect_outdated(&self) -> bool {
        self.apo_effect_knows_less_than(crossfx_core::apo::APO_BLOB_MINOR_V1_2)
    }

    /// The same for the tuning by ear, which an effect of 1.3.0 to 1.3.4 does not know: it plays
    /// everything else of the calibration.
    pub(crate) fn apo_tuning_outdated(&self) -> bool {
        self.apo_effect_knows_less_than(crossfx_core::apo::APO_BLOB_MINOR_V1_3)
    }

    fn apo_effect_knows_less_than(&self, minor: u16) -> bool {
        self.audio_mode.as_ref().and_then(|mode| mode.effective)
            == Some(crossfx_core::audio_mode::Entry::Apo)
            && self.apo_status.as_ref().is_some_and(|snapshot| {
                snapshot.fresh
                    && (snapshot.heartbeat.as_ref())
                        .is_some_and(|heartbeat| heartbeat.known_minor < minor)
            })
    }

    /// The power is off where that ends the output lane: neither a calibration nor a test sound
    /// plays.
    pub(super) fn power_ends_the_lane(&self) -> bool {
        crate::commands::POWER_ENDS_THE_LANE && !self.played_params().power
    }

    /// Windows' APO mode with nothing playing through the effect: the original FxSound runs, or the
    /// effect passes the sound through on this device (a format outside its scope, no memory). With
    /// `now_only`, by what the effect says now: the window lets the first sound ask an effect that
    /// is silent, since the format may have changed since its last word.
    fn apo_plays_no_calibration(&self, now_only: bool) -> bool {
        self.audio_mode.as_ref().and_then(|mode| mode.effective)
            == Some(crossfx_core::audio_mode::Entry::Apo)
            && (self.original_fxsound_process_running()
                || self.apo_status.as_ref().is_some_and(|snapshot| {
                    (snapshot.fresh || !now_only)
                        && snapshot
                            .heartbeat
                            .as_ref()
                            .is_some_and(|heartbeat| heartbeat.state.is_terminal())
                }))
    }

    /// What Settings ▸ Audio's "Calibrate…" says in its tooltip; `None` while the output lane
    /// plays on no device, when the button is grey.
    #[must_use]
    pub(crate) fn output_calibration_tip(&self) -> Option<String> {
        self.calibration_place
            .as_ref()
            .map(|(device, port)| tooltip(&self.settings.output_calibrations, device, port))
    }

    /// The power, whether «Like the original FxSound LLC» plays its own sound, the mute, and
    /// the effective sound mode (driver/cable/APO): any change interrupts a sound or
    /// measurement.
    fn sound_state(&self) -> (bool, bool, bool, Option<crossfx_core::audio_mode::Entry>) {
        let params = self.played_params();
        let mode = self.audio_mode.as_ref().and_then(|mode| mode.effective);
        (
            params.power,
            params.compat == DspCompat::Windows,
            params.mute,
            mode,
        )
    }

    /// The microphones the measurement page offers: every input device the app lists, with the
    /// real endpoint facts the engine propagated (`InputDeviceFacts`), never guessed from
    /// localized descriptions, and the default one.
    fn calibration_mics(&self) -> (Vec<MicOption>, Option<String>) {
        let mics: Vec<MicOption> = self
            .state
            .devices
            .iter()
            .filter(|known| known.direction == DeviceDirection::Input)
            .map(|known| {
                let facts = self
                    .input_device_facts
                    .iter()
                    .find(|facts| facts.node_name == known.name)
                    .cloned()
                    .unwrap_or_default();
                MicOption {
                    name: known.name.clone(),
                    label: if known.description.is_empty() {
                        known.name.clone()
                    } else {
                        known.description.clone()
                    },
                    bluetooth: facts.bluetooth,
                    built_in: facts.built_in,
                    virtual_node: known.is_virtual || facts.virtual_node,
                    echo_cancel: facts.echo_cancel,
                    raw_supported: facts.raw_supported,
                }
            })
            .collect();
        let default = self
            .state
            .devices
            .iter()
            .find(|known| known.direction == DeviceDirection::Input && known.is_default)
            .map(|known| known.name.clone())
            .or_else(|| mics.first().map(|mic| mic.name.clone()));
        (mics, default)
    }

    fn output_calibration_context(&self, device: &str) -> Context {
        let listed = self
            .state
            .devices
            .iter()
            .find(|known| known.direction == DeviceDirection::Output && known.name == device);
        let name = listed.map_or_else(|| device.to_owned(), |known| known.description.clone());
        let params = self.played_params();
        let facts = self
            .device_effects()
            .facts
            .as_ref()
            .and_then(|facts| facts.output(device));
        let (processed_by, leveller) = processing_facts(facts);
        let (mics, default_mic) = self.calibration_mics();
        Context {
            table: self.settings.output_calibrations.clone(),
            name,
            form_factor: listed
                .map(|known| known.form_factor.clone())
                .unwrap_or_default(),
            original_sound: params.compat == DspCompat::Windows,
            balance_off_centre: params.balance.abs() > 0.005,
            processed_by,
            leveller,
            ask_socket: cfg!(windows) && !self.has_headphones_sibling(device),
            mics,
            default_mic,
            mic_files: self.settings.mic_calibrations.clone(),
            output_rate: self.audio_status_for(DeviceDirection::Output).sample_rate,
            muted: params.mute,
            effect_outdated: self.apo_effect_outdated(),
            tuning_outdated: self.apo_tuning_outdated(),
            effects_off: !params.power,
            hidden: self.window_minimised || self.sleeping,
            power_off: self.power_ends_the_lane(),
            output_busy: self.apo_plays_no_calibration(true),
            rate: self.audio_status_for(DeviceDirection::Output).sample_rate,
            mode: self.audio_mode.as_ref().and_then(|mode| mode.effective),
        }
    }

    /// Whether the card of the output endpoint `device` shows its headphone socket as an endpoint
    /// of its own (design §5.2): another output, of the headphones' type, under the same card's
    /// name in brackets — "Динамики (Realtek(R) Audio)" beside "Наушники (Realtek(R) Audio)".
    fn has_headphones_sibling(&self, device: &str) -> bool {
        let outputs = || {
            self.state
                .devices
                .iter()
                .filter(|known| known.direction == DeviceDirection::Output && !known.is_virtual)
        };
        let Some(card) = outputs()
            .find(|known| known.name == device)
            .and_then(|known| card_of(&known.description))
        else {
            return false;
        };
        outputs().any(|known| {
            known.name != device
                && card_of(&known.description) == Some(card)
                && known.form_factor.to_ascii_lowercase().contains("headphone")
        })
    }

    fn carry_out_output_calibration(&mut self, commands: Vec<Command>) {
        for command in commands {
            match command {
                Command::Play(request) => self.send(UiToAudio::PlayProbe(request)),
                Command::Stop => self.send(UiToAudio::StopProbe),
                Command::Measure(request) => self.send(UiToAudio::Measure(request)),
                Command::StopMeasure { generation } => {
                    self.send(UiToAudio::StopMeasure { generation });
                }
                Command::Preview(entry) => self.send(UiToAudio::PreviewOutputCalibration {
                    entry: entry.map(Box::new),
                    compare: Compare::default(),
                }),
                Command::Save(entry) => self.keep_output_calibration(entry),
                Command::Remove(device, port) => {
                    self.settings
                        .output_calibrations
                        .retain(|known| !known.is_for(&device, &port));
                    self.output_calibrations_changed();
                }
                Command::KeepMicFile(entry) => {
                    crossfx_core::mic_file::keep(&mut self.settings.mic_calibrations, entry);
                    self.settings_dirty = true;
                }
                Command::RemoveMicFile(device) => {
                    (self.settings.mic_calibrations).retain(|known| known.device != device);
                    self.settings_dirty = true;
                }
                Command::Close => self.output_calibration = None,
                Command::Compared(entry, compare) => {
                    self.send(UiToAudio::PreviewOutputCalibration {
                        entry: Some(Box::new(entry)),
                        compare,
                    })
                }
                Command::OpenLink(url) => {
                    self.open_link(url);
                }
                Command::Headphones(ask) => {
                    if let Some(shelf) = &mut self.headphone_list {
                        shelf.ask(ask);
                    }
                    self.show_headphone_list();
                }
            }
        }
    }

    /// Take in what became of the list of headphone profiles, and let it go with the window.
    fn tend_headphone_list(&mut self) {
        let open = self.output_calibration.is_some();
        if (self.headphone_list.as_mut()).is_some_and(|shelf| shelf.poll(open)) {
            self.show_headphone_list();
        }
    }

    /// Hand the open window the list as it is now.
    fn show_headphone_list(&mut self) {
        if let (Some(shelf), Some(wizard)) = (&self.headphone_list, &mut self.output_calibration) {
            wizard.set_catalogue(shelf.state());
        }
    }

    /// `entry` in place of the table's for its device and port, or added. A headphone profile or a
    /// full-range response other than the table's has the hearing check's gains worked out again,
    /// whoever changed it.
    fn keep_output_calibration(&mut self, mut entry: OutputCalibration) {
        let table = &mut self.settings.output_calibrations;
        match table
            .iter_mut()
            .find(|known| known.is_for(&entry.device, &entry.port))
        {
            Some(known) => {
                refit_hearing(known, &mut entry);
                *known = entry;
            }
            None => table.push(entry),
        }
        self.output_calibrations_changed();
    }

    /// The table changed: written with the settings, and the engine has it whole.
    fn output_calibrations_changed(&mut self) {
        crossfx_core::calibration::sanitise(&mut self.settings.output_calibrations);
        self.settings_dirty = true;
        self.send(UiToAudio::SetOutputCalibrations(
            self.settings.output_calibrations.clone(),
        ));
    }
}

/// How the window reads an output's active effects for the measurement availability: the product
/// that processes it (an empty name when an effect is active but no product is known, so the
/// refusal is still made and shown with the generic sentence) and whether a volume leveller runs.
fn processing_facts(facts: Option<&OutputFacts>) -> (Option<String>, bool) {
    let Some(facts) = facts else {
        return (None, false);
    };
    let kinds = facts.shown_kinds();
    if kinds.is_empty() {
        return (None, false);
    }
    let processed_by = facts.products.first().cloned().unwrap_or_default();
    (
        Some(processed_by),
        kinds.contains(&ShownKind::VolumeLevelling),
    )
}

/// The card's name an endpoint's description ends in, in brackets.
fn card_of(description: &str) -> Option<&str> {
    let open = description.find('(')?;
    let inner = description.get(open + 1..)?.trim_end();
    inner.strip_suffix(')').filter(|card| !card.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{App, Command, card_of, processing_facts};
    use crossfx_core::enhancers::{Kind, OutputFacts};

    /// The window over a list that `answers` are fetched for: what is pressed goes to the server
    /// once, by its button, and what comes back is on the page.
    #[test]
    fn the_headphone_list_is_fetched_by_its_button_alone_and_goes_with_the_window() {
        use crate::app::App;
        use crate::catalogue::Shelf;
        use crate::catalogue::tests::made_up;
        use crate::updates::Answer;
        use crate::updates::tests::Fake;
        use crossfx_ui::dialogs::output_calibration::{CatalogueAction, OcAction, Query};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().expect("tempdir");
        let fake = Arc::new(Fake::new([Ok(Answer {
            status: 200,
            body: made_up("Acme", 1000),
            ..Answer::default()
        })]));
        let mut app = App::headless_for_tests();
        app.headphone_list = Some(Shelf::new(
            Arc::<Fake>::clone(&fake),
            Some(dir.path().join("headphones")),
            &crate::wake::Waker::new(),
        ));
        app.calibration_place = Some(("dev".to_owned(), String::new()));
        assert!(app.open_output_calibration());
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(60);
            let busy = |app: &App| {
                let shelf = app.headphone_list.as_ref().expect("a shelf");
                shelf.state().busy.is_some()
            };
            while busy(app) {
                assert!(Instant::now() < until, "the job does not end");
                app.tend_headphone_list();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let page = |app: &App| {
            let view = app.output_calibration_view().expect("the window");
            view.catalogue_page.expect("the list's page")
        };
        app.handle_output_calibration(OcAction::OpenProfile);
        app.handle_output_calibration(OcAction::Catalogue(CatalogueAction::Open));
        settle(&mut app);
        assert!(!page(&app).list && fake.asked().is_empty());
        app.handle_output_calibration(OcAction::Catalogue(CatalogueAction::Download));
        assert!(page(&app).busy.is_some(), "said at once");
        settle(&mut app);
        assert!(page(&app).list && page(&app).busy.is_none());
        let search = CatalogueAction::Search(Query::new("model 0042"));
        app.handle_output_calibration(OcAction::Catalogue(search));
        assert_eq!(page(&app).found, ["Acme Model 0042"]);
        app.cancel_output_calibration();
        app.tend_headphone_list();
        assert!(app.headphone_list.as_ref().unwrap().state().list.is_none());
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn a_cards_name_is_what_its_endpoints_names_end_in() {
        assert_eq!(
            card_of("Динамики (Realtek(R) Audio)"),
            Some("Realtek(R) Audio")
        );
        assert_eq!(card_of("Speakers"), None);
    }

    #[test]
    fn a_microphone_s_file_reaches_the_settings_and_leaves_them() {
        let file = |points: f32| crossfx_core::mic_file::MicCalibration {
            device: "mic".to_owned(),
            low_hz: 20.0,
            high_hz: 20_000.0,
            points_db: vec![points; crossfx_core::mic_file::grid(20.0, 20_000.0).len()],
            ..Default::default()
        };
        let mut app = App::headless_for_tests();
        for points in [1.0, 2.0] {
            app.settings_dirty = false;
            app.carry_out_output_calibration(vec![Command::KeepMicFile(file(points))]);
            assert_eq!(app.settings.mic_calibrations, [file(points)]);
            assert!(app.settings_dirty, "written with the next save");
            let context = app.output_calibration_context("speakers");
            assert_eq!(context.mic_files, [file(points)]);
        }
        app.settings_dirty = false;
        app.carry_out_output_calibration(vec![Command::RemoveMicFile("mic".to_owned())]);
        assert!(app.settings.mic_calibrations.is_empty() && app.settings_dirty);
    }

    #[test]
    fn an_active_effect_without_a_product_still_refuses_with_an_empty_name() {
        let facts = |kinds: Vec<Kind>, products: &[&str]| OutputFacts {
            kinds: Some(kinds),
            products: products
                .iter()
                .map(|product| (*product).to_owned())
                .collect(),
            ..OutputFacts::default()
        };
        assert_eq!(processing_facts(None), (None, false));
        assert_eq!(
            processing_facts(Some(&facts(Vec::new(), &["Realtek"]))),
            (None, false),
            "installed but not running is not processing"
        );
        assert_eq!(
            processing_facts(Some(&facts(vec![Kind::Equalizer], &[]))),
            (Some(String::new()), false),
            "an active effect with no known product is still refused"
        );
        assert_eq!(
            processing_facts(Some(&facts(vec![Kind::LoudnessEqualizer], &[]))),
            (Some(String::new()), true)
        );
        assert_eq!(
            processing_facts(Some(&facts(
                vec![Kind::Equalizer],
                &["Realtek Audio Console"]
            ))),
            (Some("Realtek Audio Console".to_owned()), false)
        );
    }
}
