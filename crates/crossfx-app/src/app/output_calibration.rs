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
use crate::output_calibration::{Command, Context, Wizard, tooltip};
use crossfx_core::DeviceDirection;
use crossfx_core::calibration::{OutputCalibration, ProbeRefusal};
use crossfx_core::enhancers::ShownKind;
use crossfx_core::messages::{DspCompat, UiToAudio};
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

    /// One look at the output lane for an open window, from [`App::poll_audio`].
    pub(crate) fn drive_output_calibration(
        &mut self,
        report: crossfx_core::calibration::ProbeReport,
        now: Instant,
    ) {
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
        let mut commands = wizard.tick(report, now);
        if changed {
            // The power or the sound mode changed under a test sound: it stops (design §4.4).
            commands.extend(wizard.interrupt());
        }
        self.carry_out_output_calibration(commands);
    }

    /// What Settings ▸ Audio's "Calibrate…" says in its tooltip; `None` while the output lane
    /// plays on no device, when the button is grey.
    #[must_use]
    pub(crate) fn output_calibration_tip(&self) -> Option<String> {
        self.calibration_place
            .as_ref()
            .map(|(device, port)| tooltip(&self.settings.output_calibrations, device, port))
    }

    /// The power and whether «Like the original FxSound LLC» plays its own sound.
    fn sound_state(&self) -> (bool, bool) {
        let params = self.played_params();
        (params.power, params.compat == DspCompat::Windows)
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
        let kinds = facts.map(crossfx_core::enhancers::OutputFacts::shown_kinds);
        let processing = kinds.as_ref().is_some_and(|kinds| !kinds.is_empty());
        let processed_by = facts
            .filter(|_| processing)
            .and_then(|facts| facts.products.first().cloned());
        let leveller = kinds
            .as_ref()
            .is_some_and(|kinds| kinds.contains(&ShownKind::VolumeLevelling));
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
                Command::Preview(entry) => self.send(UiToAudio::PreviewOutputCalibration {
                    entry: entry.map(Box::new),
                    compare: false,
                }),
                Command::Save(entry) => self.keep_output_calibration(entry),
                Command::Remove(device, port) => {
                    self.settings
                        .output_calibrations
                        .retain(|known| !known.is_for(&device, &port));
                    self.output_calibrations_changed();
                }
                Command::Close => self.output_calibration = None,
                Command::Compared(entry) => self.send(UiToAudio::PreviewOutputCalibration {
                    entry: Some(Box::new(entry)),
                    compare: true,
                }),
                Command::OpenLink(url) => {
                    self.open_link(url);
                }
            }
        }
    }

    /// `entry` in place of the table's for its device and port, or added.
    fn keep_output_calibration(&mut self, entry: OutputCalibration) {
        let table = &mut self.settings.output_calibrations;
        match table
            .iter_mut()
            .find(|known| known.is_for(&entry.device, &entry.port))
        {
            Some(known) => *known = entry,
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

/// The card's name an endpoint's description ends in, in brackets.
fn card_of(description: &str) -> Option<&str> {
    let open = description.find('(')?;
    let inner = description.get(open + 1..)?.trim_end();
    inner.strip_suffix(')').filter(|card| !card.is_empty())
}

#[cfg(test)]
mod tests {
    use super::card_of;

    #[test]
    fn a_cards_name_is_what_its_endpoints_names_end_in() {
        assert_eq!(
            card_of("Динамики (Realtek(R) Audio)"),
            Some("Realtek(R) Audio")
        );
        assert_eq!(card_of("Speakers"), None);
    }
}
