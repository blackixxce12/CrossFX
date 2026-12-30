//! Turning a parsed command line into controller actions.
//!
//! The same path serves three callers: the cold start, a second invocation forwarded over the
//! control socket, and a compositor keybind (which is just the second case). That is deliberate —
//! `hyprctl`-driven shortcuts and `crossfx --bass 8` must mean exactly the same thing, and the
//! original has the same property through its `applyConfig` (`FxController.cpp:344-602`).
//!
//! Ordering inside a single invocation is the original's, but for the devices coming before the
//! preset (see [`crate::cli::Cli::commands`]), and is load-bearing; [`crate::cli::Cli`] already
//! emits the commands in that order, so this module only has to execute them in sequence.
//!
//! It also owns what `--status` reports: [`StatusDocument`], which the event stream and D-Bus
//! send as well, and what `--list-apps` reports: [`AppListing`], which D-Bus `ListApps` sends.

use std::path::Path;

use crate::app::{App, AppRuleRefusal, detach, list_apps, select_on};
use crate::cli::{
    AppPresetChoice, Command, DeviceCommand, PowerCommand, PresetCommand, WindowCommand,
};
use crossfx_core::i18n::tr_args;
use crossfx_core::messages::AppStream;
use crossfx_core::{AppRules, AudioDevice, DeviceDirection, Effect, ParityClass, ViewMode, eq};
use crossfx_ui::{
    UiAction,
    state::{RULE_BY_APP_OVERRIDE_NOTICE, UiState},
};
use serde::Serialize;
use serde_json::Value;

/// What executing a command asks the window layer to do.
///
/// The controller itself has no window, so anything window-shaped comes back here for `main` to
/// carry out against the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowRequest {
    pub show: bool,
    pub hide: bool,
    pub toggle: bool,
    pub quit: bool,
    /// `show` is only the window «Like the original FxSound LLC» raises for a forwarded line that
    /// sets something ([`run_forwarded`]): nobody asked for the window itself, so one that cannot
    /// be opened — no display in CrossFX's environment — is no reason to stop the sound.
    pub raised_like_windows: bool,
}

impl WindowRequest {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.show && !self.hide && !self.toggle && !self.quit
    }

    /// Show the window because somebody asked for it: `--show`, the tray. Whatever raise was
    /// merged in before is then asked for too.
    pub const fn ask_to_show(&mut self) {
        self.show = true;
        self.raised_like_windows = false;
    }

    /// Both requests at once. The window shown is only raised like the original's while no side
    /// asked for it itself.
    pub const fn merge(&mut self, other: Self) {
        let asked =
            (self.show && !self.raised_like_windows) || (other.show && !other.raised_like_windows);
        self.show |= other.show;
        self.hide |= other.hide;
        self.toggle |= other.toggle;
        self.quit |= other.quit;
        self.raised_like_windows = self.show && !asked;
    }
}

/// The result of running one command line.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// Text for the invoking process's stdout — only `--status` and `--self-test` produce any.
    pub stdout: String,
    /// Text for its stderr: why a command did nothing.
    pub stderr: String,
    /// Whether the invoking process should exit non-zero.
    ///
    /// A command that silently does nothing is the worst of the three possible outcomes, and it is
    /// what `--output` used to do before the device list had arrived. Anything scripted — a
    /// systemd unit, a compositor keybind at login, an autostart entry — cannot tell that apart
    /// from success.
    pub failed: bool,
    /// What the window should do afterwards.
    pub window: WindowRequest,
}

impl Outcome {
    /// A refusal: `message` on stderr and a non-zero exit.
    fn refused(message: impl Into<String>) -> Self {
        Self {
            stderr: message.into(),
            failed: true,
            ..Self::default()
        }
    }
}

/// Execute a whole command line against the controller.
///
/// While the microphone is hidden ([`App::microphone_hidden`]) a line with any command about the
/// microphone is refused whole, before anything on it runs: the preset, band and gain commands
/// after `--edit=input` act on whichever lane the window edits, and with the microphone refused
/// that would be the speakers'. For the same reason a refused `--output=NAME` or `--input=NAME`
/// stops its line: nothing after it is done.
pub fn run(app: &mut App, commands: &[Command]) -> Outcome {
    if app.microphone_hidden() && commands.iter().any(targets_the_microphone) {
        return Outcome::refused(MICROPHONE_HIDDEN);
    }
    // Whole, for the same reason: a preset after `--input=NAME` would go to the speakers.
    if commands.iter().any(picks_a_microphone)
        && app.microphone_needs_cable_now()
        && !app.capture_microphone_pickable()
    {
        return Outcome::refused(
            crossfx_ui::dialogs::settings::microphone_needs_cable_notice(
                app.capture_apo_supported(),
            ),
        );
    }
    let mut outcome = Outcome::default();
    for (at, command) in commands.iter().enumerate() {
        let mut one = run_one(app, command);
        // A refused `--output=NAME` or `--input=NAME` leaves the edit direction where it was, so
        // the preset, band and gain commands after it would land on the other lane (review C,
        // e27-1): the rest of the line is refused with it.
        let stop = one.failed
            && at + 1 < commands.len()
            && matches!(
                command,
                Command::Output(DeviceCommand::Select(_))
                    | Command::Input(DeviceCommand::Select(_))
            );
        if stop {
            one.stderr
                .push_str("; nothing after it on the line was done");
        }
        // One reason that holds for several options of the line (the speed modes hidden) is said
        // once.
        if !one.stderr.is_empty() && !outcome.stderr.lines().any(|said| said == one.stderr) {
            if !outcome.stderr.is_empty() {
                outcome.stderr.push('\n');
            }
            outcome.stderr.push_str(&one.stderr);
        }
        outcome.failed |= one.failed;
        if !one.stdout.is_empty() {
            if !outcome.stdout.is_empty() {
                outcome.stdout.push('\n');
            }
            outcome.stdout.push_str(&one.stdout);
        }
        outcome.window.merge(one.window);
        if stop {
            break;
        }
    }
    outcome
}

/// Execute a command line a second `crossfx` forwarded over the control socket, or D-Bus handed
/// over: [`run`], and then the window the original raises for it.
///
/// `raises_like_windows` is [`crate::cli::Cli::raises_like_windows`] for a line from the socket
/// and `false` for D-Bus, whose calls come from keybinds and status bars. At «Как в оригинальном
/// FxSound LLC» = Interface and above such a line raises the window, as step 11 of `applyConfig`
/// does for every forwarded line (`FxController.cpp:523-531`, 0.4.0 audit R11) — at the level the
/// line leaves in force, since `--windows-parity` runs first on its line. `--quit` on the same line
/// wins.
pub fn run_forwarded(app: &mut App, commands: &[Command], raises_like_windows: bool) -> Outcome {
    let mut outcome = run(app, commands);
    if raises_like_windows && app.windows_parity().interface() && !outcome.window.quit {
        outcome.window.merge(WindowRequest {
            show: true,
            raised_like_windows: true,
            ..WindowRequest::default()
        });
    }
    outcome
}

/// Run a global keyboard shortcut: the very commands its option is, as a compositor's keybind
/// forwards them, with the same notifications.
pub fn run_hotkey(app: &mut App, command: crossfx_core::HotkeyCommand) -> Outcome {
    use clap::Parser as _;
    match crate::cli::Cli::try_parse_from(command.command_line().split(' ')) {
        Ok(cli) => run(app, &cli.commands()),
        Err(err) => Outcome::refused(err.to_string()),
    }
}

/// The self-test's report as a command's answer: on stdout, and failed when a check failed. The
/// environment is a parameter so a test can point the checks at a scratch prefix instead of this
/// host's installation, PipeWire socket and session bus.
fn self_test_outcome(env: &crate::selftest::Environment, json: bool) -> Outcome {
    let report = crate::selftest::run(env);
    Outcome {
        stdout: report.render(json),
        failed: !report.ok(),
        ..Outcome::default()
    }
}

/// Why a command about the microphone is refused while the microphone is hidden
/// ([`App::microphone_hidden`]). Since 1.1.0 only «Like the original FxSound LLC» = Everything
/// hides it — Settings ▸ Experimental ▸ "Microphone processing", which 1.0 named here, is drawn
/// nowhere — and this version does not offer Everything, so the text is not reached today; it
/// names the slider, the one way back once it is (review b6).
pub const MICROPHONE_HIDDEN: &str = "the microphone is hidden: set Settings > Experimental > \
                                     Like the original FxSound LLC below Everything first";

/// Whether `command` acts on the microphone: its device, its lane, its noise suppression, or the
/// window's edit direction moved onto it.
fn targets_the_microphone(command: &Command) -> bool {
    matches!(
        command,
        Command::Input(_)
            | Command::NoiseSuppression(_)
            | Command::EditDirection(DeviceDirection::Input)
    )
}

/// Whether `command` picks a microphone, which takes a virtual cable on Windows.
const fn picks_a_microphone(command: &Command) -> bool {
    matches!(
        command,
        Command::Input(DeviceCommand::Select(_) | DeviceCommand::Next)
    )
}

fn run_one(app: &mut App, command: &Command) -> Outcome {
    let mut outcome = Outcome::default();

    match command {
        Command::Status { json } => {
            outcome.stdout = if *json {
                status_json(app)
            } else {
                status_report(app)
            };
        }

        // The stream is served by the control socket itself, which hands a frame with `watch`
        // set to a broadcaster instead of to this function (0.4.0 design §10). A `Watch` that
        // gets here came in a frame that expects one answer, and one answer is not a stream.
        Command::Watch { .. } => {
            return Outcome::refused(
                "--watch is a stream: subscribe with a watch request on the control socket, as \
                 `crossfx --watch` does",
            );
        }

        // `main` answers this before the lock; a running instance handed one runs the same
        // checks, against its own installation, and answers with the same report.
        Command::SelfTest { json } => {
            let mut env = crate::selftest::Environment::detect();
            env.browser = crate::selftest::BrowserProbe::Instance(
                app.browser_address().map(|address| address.to_string()),
            );
            return self_test_outcome(&env, *json);
        }

        Command::ListApps { json } => {
            outcome.stdout = app_listing(
                app_statuses_with_rule(app.app_rules(), app.app_streams(), app.app_rule_in_force()),
                *json,
            );
        }

        Command::Power(power) => {
            let want = match power {
                PowerCommand::On => true,
                PowerCommand::Off => false,
                PowerCommand::Toggle => !app.state.power,
            };
            if want != app.state.power {
                app.handle(&[UiAction::TogglePower]);
                // The original's status line, read under CrossFX's key, is the command-line path's
                // toast (`FxController.cpp:1933`).
                app.notify_power();
            }
        }

        Command::Preset(preset) => return run_preset(app, preset),

        Command::Output(device) => return run_device(app, DeviceDirection::Output, device),
        Command::Input(device) => return run_device(app, DeviceDirection::Input, device),
        Command::ForgetDevice(name) => {
            return match app.forget_device(name) {
                Ok(_) => Outcome::default(),
                Err(refusal) => Outcome::refused(refusal.to_string()),
            };
        }
        Command::EditDirection(direction) => {
            app.handle(&[UiAction::SetEditDirection(*direction)]);
        }
        Command::NoiseSuppression(choice) => app.set_noise_suppression(*choice),
        Command::SpeedMode(mode) => {
            if let Err(refusal) = app.set_speed_mode(*mode) {
                return Outcome::refused(refusal);
            }
        }
        Command::NextSpeedMode => {
            if let Err(refusal) = app.next_speed_mode() {
                return Outcome::refused(refusal);
            }
        }
        Command::SpeedRate(rate) => {
            let mode = app.speed_mode();
            if let Err(refusal) = app.set_speed_rate_or_refuse(mode, *rate) {
                return Outcome::refused(refusal.to_string());
            }
        }
        Command::KeepPitch(keep) => {
            let on = match keep {
                PowerCommand::On => true,
                PowerCommand::Off => false,
                PowerCommand::Toggle => !app.settings().speed_keep_pitch,
            };
            if let Err(refusal) = app.set_speed_keep_pitch(on) {
                return Outcome::refused(refusal);
            }
        }
        Command::BrowserInstallUrl => match app.browser_link(crate::browser::NonceKind::Link) {
            Ok(url) => outcome.stdout = url,
            Err(refusal) => return Outcome::refused(refusal),
        },
        Command::AppPreset {
            direction,
            app: name,
            preset,
        } => return run_app_preset(app, *direction, name, preset),

        Command::NumBands(count) => {
            app.handle(&[UiAction::SetBandCount(*count as usize)]);
        }
        Command::VolumeLeveling(amount) => {
            app.handle(&[UiAction::SetVolumeLeveling(*amount)]);
        }
        Command::Balance(db) => app.handle(&[UiAction::SetBalance(*db)]),
        Command::FilterQ(q) => app.handle(&[UiAction::SetFilterQ(*q)]),
        Command::MasterGain(db) => app.handle(&[UiAction::SetMasterGain(*db)]),

        Command::View(view) => {
            if *view != app.state.view {
                app.handle(&[UiAction::ToggleView]);
            }
        }

        Command::Language(code) => app.set_language(code),
        Command::ExportUnshifted(as_they_are) => app.set_export_unshifted(*as_they_are),
        // Saved and sent to the engine; a note on stderr, never a failure, for `apo` (in
        // development: which mode runs instead) and on Linux (no sound modes).
        Command::AudioMode(mode) => {
            let note = app.audio_mode_note(mode);
            app.set_audio_mode(mode.clone());
            if let Some(note) = note {
                outcome.stderr = note;
            }
        }
        Command::AudioInputMode(mode) => {
            let note = app.audio_input_note(mode);
            app.set_audio_input_mode(mode.clone());
            if let Some(note) = note {
                outcome.stderr = note;
            }
        }

        Command::WindowsParity { level, force } => {
            if let Err(refusal) = app.set_windows_parity(*level, *force) {
                return Outcome::refused(refusal);
            }
        }

        Command::Window(window) => {
            outcome.window = match window {
                WindowCommand::Show => WindowRequest {
                    show: true,
                    ..WindowRequest::default()
                },
                WindowCommand::Hide => WindowRequest {
                    hide: true,
                    ..WindowRequest::default()
                },
                WindowCommand::Toggle => WindowRequest {
                    toggle: true,
                    ..WindowRequest::default()
                },
            };
        }

        // A list that names a band the equalizer does not have is refused whole, with the bands
        // named (0.4.0 audit #51), so that a command line written for a 31-band layout cannot
        // half-apply to a 10-band one. The original counts the pairs, not the indices
        // (`FxController.cpp:536-572`): a list with more pairs than bands was dropped without a
        // word, and one with fewer set what it could and passed the rest to a setter that ignores
        // them, also without a word.
        //
        // At «Как в оригинальном FxSound LLC» = Interface and above the pairs that fit are set and
        // the rest skipped (the approved contract, `docs/0.5.0-windows-parity.md` §2), with a note
        // rather than a failure ([`set_the_pairs_that_fit`]).
        Command::BandFrequencies(pairs) if app.windows_parity().interface() => {
            return set_the_pairs_that_fit(app, "--set_band_freq", pairs);
        }
        Command::BandGains(pairs) if app.windows_parity().interface() => {
            return set_the_pairs_that_fit(app, "--set_band_gain", pairs);
        }
        Command::BandFrequencies(pairs) => {
            if let Err(refusal) = bands_exist(app, "--set_band_freq", pairs)
                .and_then(|()| frequencies_in_range(app, pairs))
            {
                return refusal;
            }
            let actions: Vec<_> = pairs
                .iter()
                .map(|(band, hz)| UiAction::SetBandFrequency(*band, *hz))
                .collect();
            app.handle(&actions);
        }
        Command::BandGains(pairs) => {
            if let Err(refusal) = bands_exist(app, "--set_band_gain", pairs) {
                return refusal;
            }
            let actions: Vec<_> = pairs
                .iter()
                .map(|(band, db)| UiAction::SetBandGain(*band, *db))
                .collect();
            app.handle(&actions);
        }
        Command::Effects(pairs) => {
            let actions: Vec<_> = pairs
                .iter()
                .map(|(effect, value)| UiAction::SetEffect(*effect, *value))
                .collect();
            app.handle(&actions);
        }

        Command::Quit => {
            outcome.window.quit = true;
        }
    }

    outcome
}

/// `--set_band_freq` or `--set_band_gain` (`option`) at «Как в оригинальном FxSound LLC» =
/// Interface and above: every pair whose band the edit direction's equalizer has — and, for a
/// frequency, whose centre lies in that band's tuning range — is set, and the others are skipped
/// (0.4.0 audit #51, the original's side of it). The original says nothing about a pair it drops;
/// the skipped pairs are named on stderr here, and the command still succeeds.
fn set_the_pairs_that_fit(app: &mut App, option: &str, pairs: &[(usize, f32)]) -> Outcome {
    let frequencies = option == "--set_band_freq";
    let count = app.state.eq_bands.len();
    let mut skipped = Vec::new();
    let mut actions = Vec::new();
    for &(band, value) in pairs {
        if band >= count {
            skipped.push(format!("band {band}"));
        } else if frequencies {
            let (low, high) = crossfx_core::eq::band_frequency_range(band, count);
            if (low..=high).contains(&value) {
                actions.push(UiAction::SetBandFrequency(band, value));
            } else {
                skipped.push(format!("band {band} at {} Hz", exact(value)));
            }
        } else {
            actions.push(UiAction::SetBandGain(band, value));
        }
    }
    app.handle(&actions);
    Outcome {
        stderr: if skipped.is_empty() {
            String::new()
        } else {
            format!(
                "note: {option}: on {count} bands, {} skipped and the rest set",
                skipped.join(", ")
            )
        },
        ..Outcome::default()
    }
}

/// `Ok` when every band `pairs` names is one the edit direction's equalizer has now; otherwise the
/// refusal `option` fails with, naming each band that is not there and the ones that are.
fn bands_exist(app: &App, option: &str, pairs: &[(usize, f32)]) -> Result<(), Outcome> {
    let count = app.state.eq_bands.len();
    let mut missing: Vec<usize> = pairs
        .iter()
        .map(|(band, _)| *band)
        .filter(|band| *band >= count)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort_unstable();
    missing.dedup();
    let named = missing
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let bands = if missing.len() == 1 { "band" } else { "bands" };
    Err(Outcome::refused(format!(
        "{option}: the equalizer has {count} bands, 0 to {last}, so there is no {bands} {named}; \
         nothing on the list was changed (--num_bands on the same line sets the count first)",
        last = count.saturating_sub(1),
    )))
}

/// `Ok` when every centre `pairs` sets lies in its band's tuning range, the one the window's
/// wheel turns that band over ([`crossfx_core::eq::band_frequency_range`]); otherwise the refusal
/// `--set_band_freq` fails with, naming each band, its range and the frequency asked for.
///
/// The whole list is refused, as a band the equalizer does not have refuses it ([`bands_exist`]).
/// The original checks the same range in `FxController::setEqBandFrequency`
/// (`FxController.cpp:1849-1866`) and drops a frequency outside it without a word.
fn frequencies_in_range(app: &App, pairs: &[(usize, f32)]) -> Result<(), Outcome> {
    let count = app.state.eq_bands.len();
    let outside: Vec<String> = pairs
        .iter()
        .filter_map(|&(band, hz)| {
            let (low, high) = crossfx_core::eq::band_frequency_range(band, count);
            (!(low..=high).contains(&hz)).then(|| {
                format!(
                    "band {band} is tuned from {} to {} Hz, not {} Hz",
                    exact(low),
                    exact(high),
                    exact(hz)
                )
            })
        })
        .collect();
    if outside.is_empty() {
        return Ok(());
    }
    Err(Outcome::refused(format!(
        "--set_band_freq: on {count} bands, {}; nothing on the list was changed",
        outside.join(", ")
    )))
}

/// How a device name on the command line resolved against the device list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolved {
    /// A device of the lane that was asked for.
    Found(usize),
    /// A device of the *other* direction, and none of the one asked for.
    OtherDirection(usize),
    /// Nothing in the list is called that.
    NotFound,
}

/// Find the device a command line names for `lane`.
///
/// The stable `node.name` first, then what the user actually sees, because a person typing this
/// will copy the description out of the combo box. Within the lane asked for first, and only then
/// in the other direction: a USB microphone publishes a sink and a source under one description,
/// and `--output` naming that description means the sink, `--input` the source. The node name is
/// what keeps the two apart when a script needs the other one.
pub(crate) fn resolve_device(
    devices: &[AudioDevice],
    name: &str,
    lane: DeviceDirection,
) -> Resolved {
    let find = |direction: DeviceDirection| {
        devices
            .iter()
            .position(|d| d.direction == direction && d.name == name)
            .or_else(|| {
                devices
                    .iter()
                    .position(|d| d.direction == direction && d.description == name)
            })
    };
    if let Some(index) = find(lane) {
        Resolved::Found(index)
    } else if let Some(index) = find(lane.other()) {
        Resolved::OtherDirection(index)
    } else {
        Resolved::NotFound
    }
}

/// Why `--output` or `--input` (`lane`) refuses `name`, a device of the other lane: what the
/// device is, and the option that selects it.
fn other_lanes_device(name: &str, lane: DeviceDirection) -> String {
    match lane {
        DeviceDirection::Output => {
            format!("{name:?} is a microphone, not a playback device; --input selects it")
        }
        DeviceDirection::Input => {
            format!("{name:?} is a playback device, not a microphone; --output selects it")
        }
    }
}

/// `--output`, `--input`, `--next-output`, `--next-input` and their `off`.
///
/// Whatever settles a lane's device also drops a name that lane was still waiting for the device
/// list with ([`App::cancel_pending_device`]): the later command is the one that counts, and the
/// list's arrival must not bring the earlier one back.
fn run_device(app: &mut App, lane: DeviceDirection, command: &DeviceCommand) -> Outcome {
    match command {
        DeviceCommand::Detach => {
            app.cancel_pending_device(lane);
            app.handle(&[detach(lane)]);
        }
        // Dropped even when there is nowhere to move yet: `--next-output` says the held name is
        // not the one wanted any more, and the lane stays on what the settings file says.
        DeviceCommand::Next => {
            app.cancel_pending_device(lane);
            if let Some(next) = next_device(app, lane) {
                app.handle(&[select_on(lane, next)]);
            } else {
                // Nowhere to move (a lone device, or none): the lane still becomes the edit
                // direction, as a move would make it, so the gains, effects and preset after it on
                // the line act on this lane and not on the other one (review C, e27-1).
                app.handle(&[UiAction::SetEditDirection(lane)]);
            }
        }
        DeviceCommand::Select(name) => match resolve_device(&app.state.devices, name, lane) {
            Resolved::Found(index) => {
                app.cancel_pending_device(lane);
                app.handle(&[select_on(lane, index)]);
            }
            // A device of the other lane is a mistake, not a guess to act on: `--output` naming a
            // microphone would switch the input lane on and send it to that microphone. Each
            // option selects its own lane's device, and the refusal says which one this is.
            Resolved::OtherDirection(_) => {
                return Outcome::refused(other_lanes_device(name, lane));
            }
            // The list exists and nothing in it is called that. Say so, and exit non-zero: a
            // script that asked for a device it did not get has to be able to find out.
            Resolved::NotFound if app.has_seen_devices() => {
                return Outcome::refused(match lane {
                    DeviceDirection::Output => format!("no audio device is called {name:?}"),
                    DeviceDirection::Input => format!("no microphone is called {name:?}"),
                });
            }
            // The list has not arrived yet. This is the common case for anything that runs at
            // login — the control socket answers as soon as the GUI thread is up, which is before
            // PipeWire has finished enumerating — and a name that matches nothing in an *empty*
            // list is not the same as a name that matches nothing. Hold it until the list exists
            // rather than failing a command that is about to become valid.
            //
            // The lane becomes the edit direction now, as selecting the device would make it, so
            // that a `--preset` later on the line is looked up in this lane's list; the preset it
            // picks is held with the name and kept when the device is selected.
            Resolved::NotFound => {
                app.handle(&[UiAction::SetEditDirection(lane)]);
                app.select_device_when_listed(name, lane);
            }
        },
    }
    Outcome::default()
}

/// The device `--next-output` or `--next-input` should move `lane` to: the next one of that
/// direction, wrapping, or the first when the lane is detached; `None` when there is nowhere else
/// to go. "Next" in the order of the lane's device priority list, which is the order the list
/// is kept in (U4, `crate::priority::sort_by_rank`), as the original's `CMD_NEXT_OUTPUT` walks its
/// sorted output list (`FxController.cpp:1983-2011`).
///
/// Each keybind cycles its own lane and never crosses into the other: flipping the microphone
/// from a key meant for the speakers would be a surprise no user asked for
/// (`docs/spec/12-audio-io.md` §28.5), and in 0.4.0 the two lanes run side by side, so there is
/// no "current direction" left for one key to follow.
fn next_device(app: &App, lane: DeviceDirection) -> Option<usize> {
    let candidates: Vec<usize> = app
        .state
        .devices
        .iter()
        .enumerate()
        .filter(|(_, d)| d.direction == lane)
        // No microphone: a key pressed for the next one saved a cable as the user's own.
        .filter(|(_, d)| lane != DeviceDirection::Input || !d.is_virtual)
        .map(|(i, _)| i)
        .collect();
    let position = app
        .state
        .selection(lane)
        .and_then(|selected| candidates.iter().position(|&i| i == selected));
    match position {
        Some(position) => {
            let next = candidates[(position + 1) % candidates.len()];
            // A lone device is a no-op, as a lone device always was.
            (next != candidates[position]).then_some(next)
        }
        None => candidates.first().copied(),
    }
}

/// A preset option: refused, with the reason on stderr, wherever the hamburger menu would grey
/// its item out ([`App::preset_command_allowed`]) — an unknown name, an overwrite of a factory
/// preset, a rename with unsaved changes, a new name that is taken, the user-preset cap — and
/// otherwise carried out as the menu item is.
///
/// A name that is not in the edit direction's list is an error for either lane (0.4.0 design
/// §1.4, §11): 0.3.0 exited zero having done nothing, which a script cannot tell from success. A
/// name the other lane has is almost certainly that lane's preset, so the message says how to
/// reach it.
fn run_preset(app: &mut App, command: &PresetCommand) -> Outcome {
    // --undo_preset and --overwrite_preset have no name to carry: refused for 3 s after an
    // automatic switch, with the new preset's name (item 3.6, design S §4.1).
    if matches!(command, PresetCommand::Overwrite | PresetCommand::Undo)
        && let Some(refusal) = app.auto_switch_refusal(std::time::Instant::now())
    {
        return Outcome::refused(refusal);
    }
    if let Err(refusal) = app.preset_command_allowed(command) {
        return Outcome::refused(refusal.to_string());
    }
    let mut outcome = Outcome::default();
    match command {
        PresetCommand::Select(name) => {
            if let Some(index) = app.state.presets.iter().position(|p| p.name == *name) {
                app.handle(&[UiAction::SelectPreset(index)]);
                // While a rule is in force, say until when the picked preset plays.
                if app.state.direction == DeviceDirection::Output
                    && let Some(rule_app) = app.app_rule_in_force()
                {
                    let app_name = rule_app.display().to_owned();
                    outcome.stderr = tr_args(RULE_BY_APP_OVERRIDE_NOTICE, &[&app_name]);
                }
            }
        }
        PresetCommand::SaveAs(name) => app.handle(&[UiAction::SavePresetAs(name.clone())]),
        PresetCommand::Overwrite => {
            let acted = app.state.preset().map(|p| p.name.clone());
            app.handle(&[UiAction::SavePreset]);
            if let Some(name) = acted {
                outcome.stdout = name;
            }
        }
        PresetCommand::Undo => {
            let acted = app.state.preset().map(|p| p.name.clone());
            app.handle(&[UiAction::UndoPresetChanges]);
            if let Some(name) = acted {
                outcome.stdout = name;
            }
        }
        // The menu's Rename in one step: the saved file moves, everything that named the preset
        // follows it, and the stream hears the new name once.
        PresetCommand::Rename(name) => app.rename_preset(name),
        PresetCommand::Delete => app.handle(&[UiAction::DeletePreset]),
        PresetCommand::Next => app.cycle_preset(true),
        PresetCommand::Previous => app.cycle_preset(false),
    }
    outcome
}

/// `--app-preset APP=PRESET` and `--app-input-preset APP=PRESET`, and D-Bus's `SetAppPreset`:
/// the preset the applications `name` names run through in `lane` ([`App::set_named_app_preset`]).
///
/// A preset `lane`'s list does not have is refused, with a word on where it is when the other
/// lane's list has it, as `--preset` says it. A name no remembered application answers to is not
/// an error — CrossFX keeps the preset for the Flatpak id, program or name the text looks like
/// ([`crate::app::unseen_key`]), the game that has not been started yet — but it is said, on
/// stderr, since a mistyped name is just as new to CrossFX. So is a choice a cold start holds
/// until it has heard which applications play and record ([`App::hold_app_presets`]).
fn run_app_preset(
    app: &mut App,
    lane: DeviceDirection,
    name: &str,
    preset: &AppPresetChoice,
) -> Outcome {
    if lane == DeviceDirection::Input && !crossfx_core::PLATFORM.app_input_presets {
        return Outcome::refused(
            "presets for applications that record are not available on Windows".to_owned(),
        );
    }
    let runs = match lane {
        DeviceDirection::Output => "plays",
        DeviceDirection::Input => "records",
    };
    match app.set_named_app_preset(name, lane, preset.name()) {
        Ok(done) if done.held => Outcome {
            stderr: format!(
                "note: CrossFX remembers no application called {name:?}; it chooses the preset \
                 once it has heard which applications play and record, for one of them that \
                 answers to the name or else for {} (--list-apps shows the applications CrossFX \
                 knows)",
                crate::app::unseen_description(&crate::app::unseen_key(name))
            ),
            ..Outcome::default()
        },
        Ok(done) if done.apps.is_empty() => Outcome {
            stderr: format!(
                "note: CrossFX has not seen an application called {name:?}, so it follows \
                 CrossFX's preset already"
            ),
            ..Outcome::default()
        },
        Ok(done) if done.unseen => Outcome {
            stderr: format!(
                "note: CrossFX has not seen an application called {name:?}; the preset is kept for \
                 {} and runs once it {runs} (--list-apps shows the applications CrossFX knows)",
                done.apps
                    .first()
                    .map_or_else(|| format!("{name:?}"), crate::app::unseen_description)
            ),
            ..Outcome::default()
        },
        Ok(_) => Outcome::default(),
        Err(refusal) => {
            let mut message = refusal.to_string();
            if let AppRuleRefusal::UnknownPreset { direction, name } = &refusal
                && app.lane_has_preset(direction.other(), name)
            {
                message.push_str(match direction {
                    DeviceDirection::Output => {
                        "; it is an input preset, which --app-input-preset gives"
                    }
                    DeviceDirection::Input => "; it is an output preset, which --app-preset gives",
                });
            }
            Outcome::refused(message)
        }
    }
}

/// One remembered application, as the status document's `apps`, `--list-apps` and D-Bus
/// `ListApps` list it: who it is, what the user chose for it, and what it runs through now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppStatus {
    /// The name the window shows: the application's own name, else its program, else its Flatpak
    /// id. `--app-preset` takes it back.
    pub name: String,
    /// The program, as PipeWire reported it; empty when it did not.
    pub binary: String,
    /// The Flatpak id; empty for an application that is not one.
    pub flatpak: String,
    /// Whether it plays or records now.
    pub running: bool,
    /// Its playback preset of its own, as the store has it; `null` while it follows the output
    /// lane's.
    pub output_preset: Option<String>,
    /// Its recording preset of its own; `null` while it follows the input lane's.
    pub input_preset: Option<String>,
    /// What it runs through now, per lane.
    pub routed: RoutedStatus,
}

/// Per lane, the preset of the route CrossFX has moved an application's streams onto — what
/// `app_routed` last said. `null` while they are on the lane's own chain: it follows the lane,
/// it is not playing or recording there, or its route could not be made.
///
/// On Windows there are no routes of their own: `routed.output` is the preset of the application's
/// rule while that rule is in force (`output.app_rule`), even when a hand pick overrides what is
/// heard. `AppStream.route` stays `null` there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RoutedStatus {
    pub output: Option<String>,
    pub input: Option<String>,
}

/// What `--list-apps --json` prints and D-Bus `ListApps` answers: the status document's
/// `schema` and its `apps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppListing {
    /// [`STATUS_SCHEMA`].
    pub schema: u32,
    pub apps: Vec<AppStatus>,
}

/// Every application of `rules`, in the order Settings ▸ Applications lists them
/// ([`list_apps`]), with what `streams` — the engine's last report — say they are doing.
#[must_use]
pub fn app_statuses(rules: &AppRules, streams: &[AppStream]) -> Vec<AppStatus> {
    app_statuses_with_rule(rules, streams, None)
}

/// [`app_statuses`], with the Windows output rule in force ([`App::app_rule_in_force`]): there
/// are no per-route `AppStream.route` values, so `routed.output` is that rule's own preset while
/// it is in force — matching `app_routed` — even when a hand pick overrides what is heard.
#[must_use]
pub fn app_statuses_with_rule(
    rules: &AppRules,
    streams: &[AppStream],
    rule_in_force: Option<&crossfx_core::AppKey>,
) -> Vec<AppStatus> {
    list_apps(rules, streams)
        .into_iter()
        .map(|listed| {
            let rule = listed.rule;
            let own = |direction: DeviceDirection| {
                rule.has_preset(direction)
                    .then(|| rule.preset(direction).to_owned())
            };
            let routed = |direction: DeviceDirection| {
                listed.routed[match direction {
                    DeviceDirection::Output => 0,
                    DeviceDirection::Input => 1,
                }]
                .map(str::to_owned)
            };
            let in_force_preset = if crossfx_core::PLATFORM.app_presets_at_once {
                None
            } else {
                rule_in_force
                    .and_then(|key| {
                        rules
                            .rule(key)
                            .filter(|own_rule| std::ptr::eq(*own_rule, rule))
                            .and_then(|_| rules.preset_for(key, DeviceDirection::Output))
                    })
                    .filter(|preset| !preset.trim().is_empty())
                    .map(str::to_owned)
            };
            AppStatus {
                name: rule.key.display().to_owned(),
                binary: rule.key.binary.clone(),
                flatpak: rule.key.flatpak.clone(),
                running: listed.is_running(),
                output_preset: own(DeviceDirection::Output),
                input_preset: own(DeviceDirection::Input),
                routed: RoutedStatus {
                    output: routed(DeviceDirection::Output).or(in_force_preset),
                    input: routed(DeviceDirection::Input),
                },
            }
        })
        .collect()
}

/// What `--list-apps` prints for `apps`: [`AppListing`] as one JSON object, or one line per
/// application of `key=value` pairs, spelled as `crossfx --watch` spells them — a value with a
/// space in it quoted, `null` left empty:
///
/// ```text
/// name="Battlefield 6" binary=bf6.exe flatpak="" running=true output_preset=Gaming input_preset= routed.output=Gaming routed.input=
/// ```
///
/// Nothing at all when no application is remembered.
#[must_use]
pub fn app_listing(apps: Vec<AppStatus>, json: bool) -> String {
    if json {
        let listing = AppListing {
            schema: STATUS_SCHEMA,
            apps,
        };
        return serde_json::to_string(&listing).unwrap_or_else(|err| {
            log::error!("could not serialise the application listing: {err}");
            "{}".to_owned()
        });
    }
    let lines: Vec<String> = apps
        .iter()
        .map(|app| {
            let mut line = String::new();
            for (key, value) in [
                ("name", Value::from(app.name.as_str())),
                ("binary", Value::from(app.binary.as_str())),
                ("flatpak", Value::from(app.flatpak.as_str())),
                ("running", Value::from(app.running)),
                ("output_preset", Value::from(app.output_preset.clone())),
                ("input_preset", Value::from(app.input_preset.clone())),
                ("routed.output", Value::from(app.routed.output.clone())),
                ("routed.input", Value::from(app.routed.input.clone())),
            ] {
                crate::events::push_plain(&mut line, key, &value);
            }
            line.trim_start().to_owned()
        })
        .collect();
    lines.join("\n")
}

/// `--list-apps` with no CrossFX running: the store at `path` listed as [`app_listing`] lists
/// it, with nothing running and nothing routed.
///
/// Read only: a file that does not load is reported and left where it is, rather than moved
/// aside as the instance's own load does ([`AppRules::load_from`]) — a question does not tidy the
/// user's files. A missing file is an empty store.
#[must_use]
pub fn store_listing(path: &Path, json: bool) -> Outcome {
    let rules = match std::fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<AppRules>(&text) {
            Ok(mut rules) => {
                rules.sanitise();
                rules
            }
            Err(err) => {
                return Outcome::refused(format!("{} does not load: {err}", path.display()));
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => AppRules::default(),
        Err(err) => return Outcome::refused(format!("{}: {err}", path.display())),
    };
    Outcome {
        stdout: app_listing(app_statuses(&rules, &[]), json),
        ..Outcome::default()
    }
}

/// What `crossfx` says when it cannot find a running CrossFX to answer.
pub const NOT_RUNNING: &str = "CrossFX is not running";

/// Whether a command line starts CrossFX when none runs: [`answer_without_an_instance`] has
/// nothing to say to it, and it does so without reading or writing a file. `main` asks it of the
/// line of a start that finds another instance holding the lock, to know whether to wait for that
/// instance to leave ([`crate::ipc::Client::forward_or_take_over`]) or to leave it be: a
/// `--status` probe is never made into a start by waiting.
#[must_use]
pub fn starts_an_instance(commands: &[Command]) -> bool {
    let asks_a_running_instance = matches!(
        commands,
        [Command::ListApps { .. }
            | Command::Status { .. }
            | Command::Watch { .. }
            | Command::BrowserInstallUrl]
    );
    let forgets_only = !commands.is_empty()
        && commands
            .iter()
            .all(|command| matches!(command, Command::ForgetDevice(_)));
    let steps_from_nothing = commands.iter().any(|command| {
        matches!(
            command,
            Command::Output(DeviceCommand::Next) | Command::Input(DeviceCommand::Next)
        )
    });
    !(asks_a_running_instance
        || forgets_only
        || steps_from_nothing
        || commands.contains(&Command::Quit))
}

/// The answer to a command line that has no CrossFX to ask, or `None` when it starts one.
///
/// `main` asks this once it holds the lock, before the engine starts, with the line's
/// [`Cli::commands`](crate::cli::Cli::commands): the same list a running instance would run, so a
/// line means the same thing whether CrossFX runs or not. `--watch --list-apps` is the listing
/// either way, and so is `--quit --list-apps`.
///
/// * `--list-apps` is answered from the store at `store` ([`store_listing`]), and nothing
///   starts.
/// * `--status` and `--watch` have nobody to ask, and starting CrossFX to answer would be the
///   opposite of what was asked: [`NOT_RUNNING`], and a failure.
/// * `--quit` has nothing to stop: [`NOT_RUNNING`] too, but what was asked for is true already,
///   so not a failure. A `--forget-device` on that line is still done to the settings file, as a
///   running CrossFX forgets the device before it quits (0.4.0 review FA), and its refusal is
///   the line's; the rest of the line is not carried out.
/// * `--next-output` and `--next-input` step a lane from the device it is on, and a start has
///   none: the lane attaches to its device only once PipeWire has listed them, and to which one
///   is the lane's own rules' call, so "the next one" is not known. The line is refused, with
///   what to run instead, and nothing on it is done or started. Every other option that sets
///   something is carried out by the start (`Command::honoured_at_cold_start`).
/// * `--forget-device` alone is done to the settings file at `settings`
///   ([`forget_in_the_settings_file`]), and nothing starts: the script or keybind that ran it
///   hears whether it worked and goes on, rather than becoming CrossFX. Beside options that
///   start CrossFX it is done the same way before they do (`main`), so it is not here. Beside
///   `--status`, `--watch`, `--self-test` or `--list-apps` it is a parse error, since a report
///   runs alone and would drop it (`Cli`).
///
/// `--self-test` is not here: `main` answers it before it tries the lock at all.
#[must_use]
pub fn answer_without_an_instance(
    commands: &[Command],
    store: &Path,
    settings: &Path,
) -> Option<Outcome> {
    match commands {
        [Command::ListApps { json }] => Some(store_listing(store, *json)),
        [Command::Status { .. } | Command::Watch { .. } | Command::BrowserInstallUrl] => {
            Some(Outcome::refused(NOT_RUNNING))
        }
        _ if commands.contains(&Command::Quit) => {
            let forgotten = forget_in_the_settings_file(commands, settings);
            let stderr = if forgotten.stderr.is_empty() {
                NOT_RUNNING.to_owned()
            } else {
                format!("{}\n{NOT_RUNNING}", forgotten.stderr)
            };
            Some(Outcome {
                stderr,
                failed: forgotten.failed,
                ..Outcome::default()
            })
        }
        [_, ..]
            if commands
                .iter()
                .all(|command| matches!(command, Command::ForgetDevice(_))) =>
        {
            Some(forget_in_the_settings_file(commands, settings))
        }
        _ => commands.iter().find_map(|command| {
            let (option, pick) = match command {
                Command::Output(DeviceCommand::Next) => ("--next-output", "--output=NAME"),
                Command::Input(DeviceCommand::Next) => ("--next-input", "--input=NAME"),
                _ => return None,
            };
            Some(Outcome::refused(format!(
                "{NOT_RUNNING}, so {option} has no device to step from; nothing on the command \
                 line was done and nothing was started (start CrossFX first, or name the \
                 device with {pick})"
            )))
        }),
    }
}

/// Every `--forget-device` in `commands`, done to the settings file at `path` with no CrossFX
/// running (0.4.0 audit #34): what [`App::forget_device`] does, less its two waits.
///
/// A running CrossFX refuses a device that is plugged in, since it would learn it again at once,
/// and refuses every name until PipeWire has listed the devices. With none running, nothing is
/// attached to any device and nothing will learn one until CrossFX starts, which is then a start
/// like the first one for that device: so every entry counts as unplugged, and the name is
/// forgotten from the file at once ([`crate::app::forget_device_in`]). A name neither priority
/// list has is refused as the instance refuses it.
///
/// Called only while `main` holds the instance lock, so no CrossFX writes the file meanwhile. A
/// file that does not load is reported and left where it is, as [`store_listing`] leaves the
/// store; a missing file knows no device. The file is written only when something was forgotten.
#[must_use]
pub fn forget_in_the_settings_file(commands: &[Command], path: &Path) -> Outcome {
    let names: Vec<&str> = commands
        .iter()
        .filter_map(|command| match command {
            Command::ForgetDevice(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    if names.is_empty() {
        return Outcome::default();
    }
    let mut settings = match std::fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<crossfx_core::Settings>(&text) {
            Ok(mut settings) => {
                settings.sanitise();
                settings
            }
            Err(err) => {
                return Outcome::refused(format!(
                    "{} does not load: {}",
                    path.display(),
                    crossfx_core::settings::parse_error(&text, &err)
                ));
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => crossfx_core::Settings::default(),
        Err(err) => return Outcome::refused(format!("{}: {err}", path.display())),
    };
    let mut refusals = Vec::new();
    let mut forgot = false;
    for name in names {
        match crate::app::forget_device_in(&mut settings, name, |_| false) {
            Ok(_) => forgot = true,
            Err(refusal) => refusals.push(refusal.to_string()),
        }
    }
    if forgot && let Err(err) = settings.save_to(path) {
        refusals.push(format!("{}: {err}", path.display()));
    }
    if refusals.is_empty() {
        Outcome::default()
    } else {
        Outcome::refused(refusals.join("\n"))
    }
}

/// How long a running CrossFX holds a forwarded line with a `--forget-device`, a `--next-output`
/// or a `--next-input` in it for PipeWire's first device list ([`waits_for_the_device_list`]):
/// long enough for a PipeWire that answers at all, and a second short of
/// [`crate::ipc::HANDLER_TIMEOUT`], so the caller still hears back rather than its own timeout
/// when none comes.
pub const DEVICE_LIST_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether `commands` should wait for the device list before `app` runs them: a
/// `--forget-device`, `--next-output` or `--next-input` (or D-Bus `ForgetDevice`, `NextOutput`,
/// `NextInput`) that reaches an instance so young that PipeWire has not listed the devices yet — a
/// call that started CrossFX through the bus (`--activated`), or a script that runs
/// `crossfx --next-output` right after `crossfx &`. [`App::forget_device`] can only refuse then,
/// and a step has no list to step through, so it went nowhere and still succeeded (0.4.0); held
/// until the list is in, for at most [`DEVICE_LIST_WAIT`], each does what it says. Without an
/// engine no list will come, and the line runs at once.
#[must_use]
pub fn waits_for_the_device_list(app: &App, commands: &[Command]) -> bool {
    !app.has_seen_devices()
        && app.has_audio()
        && commands.iter().any(|command| {
            matches!(
                command,
                Command::ForgetDevice(_)
                    | Command::Output(DeviceCommand::Next)
                    | Command::Input(DeviceCommand::Next)
            )
        })
}

/// The compatibility number of [`StatusDocument`], its `schema` key, which the listings
/// (`--list-apps --json`, D-Bus `ListPresets`, `ListDevices`, `ListApps`) carry too.
///
/// The rule, as the man page's STATUS DOCUMENT writes it for clients: adding a key never changes
/// the number; removing or renaming a key, or changing its meaning or its JSON type, raises it by
/// one — and a meaning that has to change gets a new key beside the old one instead. CrossFX's
/// document starts at 1.
pub const STATUS_SCHEMA: u32 = 1;

/// Everything `--status` reports, in the shape `--status --json` prints it.
///
/// `preset`, `device` and `edit_direction` are what the window shows: the **edit direction**'s.
/// Beside them a block per lane, the microphone's telemetry and the echo canceller; and the
/// document is a superset of the one the original's `--status` writes (`FxController::printStatus`,
/// `FxController.cpp:609-683`; review item U14): `presets`, `selected_preset`,
/// `output_devices`, `selected_output`, `equalizer` and the original's names in `effects` mean what
/// they mean there and have the JSON kinds they have there, so a client written against the
/// original (`fxmcp`'s `status.go`) reads this one. What the original's names cannot carry goes
/// under names of its own: each device's `node_name` and whether it is present, in
/// `output_device_list` and `input_device_list`. Public so the event stream's `status` event and
/// D-Bus `GetStatus` send this same document.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusDocument {
    /// [`STATUS_SCHEMA`].
    pub schema: u32,
    pub version: &'static str,
    pub power: bool,
    /// The edit direction's lane: `processing`, `idle`, or `unavailable` without an engine.
    pub audio: &'static str,
    /// The edit direction's preset, with `*` when it has unsaved changes, as the combo shows it.
    pub preset: String,
    /// The edit direction's device, by description.
    pub device: Option<String>,
    /// The edit direction, `output` or `input`: the lane the window shows.
    pub edit_direction: &'static str,
    pub view: &'static str,
    /// The theme the window is actually drawn in: `dark` or `light`. A custom theme preset is
    /// dark-only, so `theme` stays `dark` even when the stored dark/light mode is light.
    pub theme: &'static str,
    /// The theme preset actually drawn, by its key (`default`, `nord`, …). Gives way to
    /// `default` at «Like the original FxSound LLC» = Interface and above, as the palette does;
    /// the stored choice is kept in `settings.toml`. Additive under schema 1.
    pub theme_preset: &'static str,
    pub effects: EffectLevels,
    pub master_gain_db: i64,
    pub balance_db: i64,
    pub volume_leveling: f64,
    pub filter_q: f64,
    pub eq: EqStatus,
    pub format: FormatStatus,
    pub ring: RingStatus,
    pub output: LaneStatus,
    pub input: InputLaneStatus,
    pub input_meters: InputMeters,
    pub echo_cancel: EchoCancelStatus,
    /// Whether the PC's sound is mixed into the processed microphone (Windows, 1.2), additive
    /// under schema 1: the setting, whether it is mixing, and the engine's short reason key when
    /// it is not (`""`, `"microphone_off"`, `"starting"`, `"idle"`, `"no_output"`,
    /// `"old_windows"`, `"capture_unknown"`, `"process_unknown"`, `"render_unknown"`,
    /// `"unavailable"`).
    pub pc_sound_in_mic: PcSoundStatus,
    /// The edit direction's presets, as the original lists its one set: factory and bonus presets
    /// under `built_in`, the user's own under `user_defined`.
    pub presets: PresetLists,
    /// The edit direction's preset by the name `--preset` takes; `null` while the lane has none.
    pub selected_preset: Option<String>,
    /// The speakers' presets, whichever lane the window is editing.
    pub output_presets: PresetLists,
    /// The microphone's voice presets, whichever lane the window is editing.
    pub input_presets: PresetLists,
    /// The playback devices PipeWire has now, by description, in `output_device_list`'s order:
    /// the original's list, an array of names (`FxController.cpp:638-644`), which `status.go` reads
    /// as `[]string`.
    pub output_devices: Vec<String>,
    /// The same for the microphones.
    pub input_devices: Vec<String>,
    /// Every playback device the priority list knows, in its order, present or not, and any it
    /// does not know yet after them.
    pub output_device_list: Vec<DeviceStatus>,
    /// The same for the microphones.
    pub input_device_list: Vec<DeviceStatus>,
    /// The output lane's device by description, as the original names it; `null` while detached.
    pub selected_output: Option<String>,
    /// The input lane's microphone by description; `null` while detached.
    pub selected_input: Option<String>,
    /// The edit direction's equalizer and gain stage, band by band.
    pub equalizer: Equalizer,
    /// Every application CrossFX remembers, the ones playing or recording now first, with the
    /// presets of their own and what they run through now (`docs/0.4.0-apps.md`).
    pub apps: Vec<AppStatus>,
    /// «Как в оригинальном FxSound LLC» / "Like the original FxSound LLC": `off`, `interface`,
    /// `sound` or `full`.
    pub windows_parity: &'static str,
    /// Whether the applications' own presets are hidden by «Как в оригинальном FxSound LLC» =
    /// Everything, so a panel widget can grey its part for them rather than fail.
    pub apps_hidden: bool,
    /// The speed modes and the browser script (item 3.10, design §5.4), additive under schema 1.
    pub speed_mode: SpeedModeStatus,
    /// The sound mode on Windows (item 3.5, the selector design §7.8), additive under schema 1:
    /// the choice, the entry CrossFX runs and why, and the four entries. `null` on Linux, which has
    /// no sound modes, and on Windows until the engine has first read the endpoints.
    pub audio_mode: Option<AudioModeStatus>,
    /// The microphone's audio input (Windows, 1.2.1), additive under schema 1: choice, path,
    /// honest reason, set-up target, entries and capture registration flags. `null` on Linux and
    /// before the engine's first input resolution.
    pub audio_input: Option<AudioInputStatus>,
    /// CrossFX's own effect in Windows' audio engine (APO), additive under schema 1 (rev 4
    /// R4-D42): `{ "shipped": false }` in a build without it, otherwise the registration, state,
    /// record, heartbeat and freshness fields. `null` on Linux.
    pub apo: Option<ApoStatus>,
    /// The FxSound driver (Windows; the driver design §4.10, K13), additive under schema 1: the one
    /// CrossFX's setup installed where it is there, else another program's. `null` on Linux and
    /// until the engine has first read the endpoints.
    pub fxsound_driver: Option<FxsoundDriverStatus>,
    /// How this copy was installed: `setup`, `msi` or `zip` (any copy that is not the installed
    /// one). `null` on Linux and until the engine has first read the endpoints.
    pub edition: Option<&'static str>,
    /// Per lane, what another application holds in exclusive mode while the lane waits for "Try
    /// again" or a change (the driver design §4.6): `virtual_device`, `device`, or `null`. `null`
    /// as a whole on Linux.
    pub exclusive_hold: Option<ExclusiveHoldStatus>,
    /// Whether the original FxSound runs, so that the lanes stand aside (§4.7; the detection
    /// `audio_mode.waiting` reads too). `null` on Linux.
    pub original_fxsound_running: Option<bool>,
    /// The real device the output lane plays to from its virtual device, with its mute and slider in
    /// Windows. `null` on Linux and while the lane does not play.
    pub real_output: Option<RealOutputStatus>,
    /// The effects Windows and the devices' makers apply, and what CrossFX finds worth telling of
    /// them. `null` on Linux and until they have first been read.
    pub device_effects: Option<DeviceEffectsStatus>,
}

/// "Your PC's sound along with the microphone" in the status document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PcSoundStatus {
    /// Asked for in Settings.
    pub on: bool,
    /// Mixing the PC's sound into the processed microphone now.
    pub running: bool,
    /// The engine's short reason key when not mixing, or empty.
    pub detail: String,
}

impl PcSoundStatus {
    fn of(app: &App) -> Self {
        Self {
            on: app.state.pc_sound_on,
            running: app.state.pc_sound_running,
            detail: app.pc_sound_detail().trim().to_owned(),
        }
    }
}

/// The `real_output` object of the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RealOutputStatus {
    pub name: String,
    pub id: String,
    /// Whether Windows has it muted, and its slider in per cent; `null` when not known.
    pub muted: Option<bool>,
    pub percent: Option<u8>,
    /// Its level is low, so that everything is quieter than Windows' slider shows (1.1.2).
    pub quiet: bool,
}

impl RealOutputStatus {
    fn of(output: &crossfx_core::silent_output::RealOutput) -> Self {
        Self {
            name: output.label.clone(),
            id: output.device.clone(),
            muted: output.levels.map(|levels| levels.muted),
            percent: output.levels.map(|levels| levels.percent),
            quiet: output.quiet.low,
        }
    }

    /// The text `--status` line's value, while nothing can be heard of the device or it is low.
    fn silent_line(&self) -> Option<String> {
        match (self.muted?, self.percent?) {
            (true, _) => Some(format!("{} is muted in Windows", self.name)),
            (false, 0) => Some(format!("{} is at 0 % in Windows", self.name)),
            (false, percent) if self.quiet => Some(format!(
                "{} is at {percent} %: it is quieter than Windows shows",
                self.name
            )),
            (false, _) => None,
        }
    }
}

/// The `device_effects` object of the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceEffectsStatus {
    /// Every active output.
    pub outputs: Vec<OutputEffectsStatus>,
    /// Every active microphone.
    pub microphones: Vec<MicrophoneEffectsStatus>,
    pub findings: Vec<EffectFindingStatus>,
}

/// One of [`DeviceEffectsStatus::outputs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputEffectsStatus {
    pub name: String,
    pub id: String,
    /// `real`, `virtual` or `other`: what the output lane uses it as.
    pub role: &'static str,
    /// The spatial format's name, `off`, `unknown_format`, or `null` when not known.
    pub spatial: Option<&'static str>,
    /// The kinds of effects that run there, as the device's maker declares them.
    pub kinds: Option<Vec<&'static str>>,
    /// Whose effects are installed there.
    pub products: Vec<String>,
    /// Whether its "Audio enhancements" are switched off; `null` when Windows keeps no word on it.
    pub enhancements_disabled: Option<bool>,
    /// The program whose virtual device it is, where CrossFX knows it.
    pub program: Option<&'static str>,
}

/// One of [`DeviceEffectsStatus::microphones`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MicrophoneEffectsStatus {
    pub name: String,
    pub id: String,
    /// `chosen`, `cable` or `other`: what the microphone lane uses it as.
    pub role: &'static str,
    /// `enabled`, `not_enabled`, `not_supported`, or `null` when not known.
    pub voice_clarity: Option<&'static str>,
    /// Whether CrossFX takes it without Windows' processing; `null` for every one but the chosen,
    /// and while its lane does not run.
    pub raw: Option<bool>,
    /// The program whose virtual device it is, where CrossFX knows it.
    pub program: Option<&'static str>,
}

/// One of [`DeviceEffectsStatus::findings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectFindingStatus {
    /// `spatial_twice`, `voice_twice` (which raise a notice), `spatial_other_place`, `voice_cable`
    /// or `device_effects`.
    pub id: &'static str,
    pub device: String,
    /// Its notice was shown before.
    pub asked: bool,
}

impl DeviceEffectsStatus {
    fn of(app: &App) -> Option<Self> {
        let effects = app.device_effects();
        let (facts, lanes) = (effects.facts.as_ref()?, &effects.lanes);
        Some(Self {
            outputs: facts
                .outputs
                .iter()
                .map(|output| OutputEffectsStatus {
                    name: output.label.clone(),
                    id: output.id.clone(),
                    role: lanes.role(&output.id),
                    spatial: output.spatial.map(crossfx_core::enhancers::Spatial::key),
                    kinds: output
                        .kinds
                        .as_ref()
                        .map(|kinds| kinds.iter().map(|kind| kind.key()).collect()),
                    products: output.products.clone(),
                    enhancements_disabled: output.enhancements_disabled,
                    program: output.program,
                })
                .collect(),
            microphones: facts
                .microphones
                .iter()
                .map(|microphone| {
                    let role = lanes.role(&microphone.id);
                    MicrophoneEffectsStatus {
                        name: microphone.label.clone(),
                        id: microphone.id.clone(),
                        role,
                        voice_clarity: microphone
                            .voice_clarity
                            .map(crossfx_core::enhancers::VoiceClarity::key),
                        raw: lanes.raw.filter(|_| role == "chosen"),
                        program: microphone.program,
                    }
                })
                .collect(),
            findings: app
                .device_effect_findings()
                .into_iter()
                .map(|finding| EffectFindingStatus {
                    id: finding.id.key(),
                    asked: finding.asked(&app.settings().device_notices),
                    device: finding.label,
                })
                .collect(),
        })
    }
}

/// The `fxsound_driver` object of the status (the driver design §4.10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FxsoundDriverStatus {
    /// Whether an FxSound or DFX devnode is there, working or not.
    pub present: bool,
    /// Which driver it runs: `fxvad` or `dfx`; `null` where none is there, and for another
    /// program's FxSound device known by its name alone.
    pub kind: Option<&'static str>,
    /// Its version, where CrossFX knows it: the driver CrossFX's helper bound, as CrossFX's record
    /// keeps it — never this build's pin, which an older installed driver may not be (pb17);
    /// `null` where the record holds none, and for another program's.
    pub version: Option<String>,
    /// That version's date, as ISO 8601, likewise.
    pub date: Option<String>,
    /// `crossfx` (CrossFX's setup installed it: its record and tag say so) or `other`; `null`
    /// where none is there.
    pub installed_by: Option<&'static str>,
    /// Why it does not work, as the selector's reason codes say it (`disabled_device`,
    /// `disabled_endpoint`, `problem_code`, `no_endpoint`, `other_session`), or `null` while it
    /// works or is not there.
    pub problem: Option<&'static str>,
    /// Its problem code, with `problem_code` and `disabled_device` (22).
    pub problem_code: Option<u32>,
    /// CrossFX in another user's session holds its lane.
    pub held_by_other_session: bool,
    /// `FxvadOutcome`, the helper's last install run's exit code (0 installed, 30 restart
    /// pending, 12, 13, 20, 21 failed, …), or `null` where no run wrote one.
    pub last_install_outcome: Option<u32>,
}

impl FxsoundDriverStatus {
    /// The driver on the engine's `facts`: entry 3's devnode where there is one, else entry 4's.
    #[must_use]
    pub fn of(facts: &crossfx_core::audio_mode::ModeFacts) -> Self {
        use crossfx_core::audio_mode::DriverState;
        use crossfx_core::fxvad::DriverKind;
        let ours = facts.crossfx_driver.devnode;
        let (state, installed_by, kind) = match (ours, facts.other_driver) {
            (Some(state), _) => (Some(state), Some("crossfx"), Some(DriverKind::Fxvad)),
            (None, Some(state)) => (Some(state), Some("other"), facts.other_kind),
            (None, None) => (None, None, None),
        };
        let own = ours.map(|_| facts.crossfx_driver);
        Self {
            present: state.is_some(),
            kind: kind.map(|kind| match kind {
                DriverKind::Fxvad => "fxvad",
                DriverKind::Dfx => "dfx",
            }),
            version: own
                .and_then(|own| own.installed_version)
                .map(|version| version.to_string()),
            date: own
                .and_then(|own| own.installed_date)
                .map(|date| date.to_string()),
            installed_by,
            problem: state
                .and_then(DriverState::reason)
                .map(crossfx_core::audio_mode::Reason::code),
            problem_code: match state {
                Some(DriverState::Problem(code)) => Some(code),
                Some(DriverState::DisabledDevice) => Some(22),
                _ => None,
            },
            held_by_other_session: state == Some(DriverState::HeldElsewhere),
            last_install_outcome: facts.crossfx_driver.outcome,
        }
    }

    /// The text `--status`'s line: `crossfx fxvad 14.1.0.0 (2021-03-17), working`, `other dfx,
    /// problem_code 52`, `none`.
    #[must_use]
    pub fn line(&self) -> String {
        let Some(by) = self.installed_by else {
            return "none".to_owned();
        };
        let mut line = by.to_owned();
        if let Some(kind) = self.kind {
            line = format!("{line} {kind}");
        }
        match (&self.version, &self.date) {
            (Some(version), Some(date)) => line = format!("{line} {version} ({date})"),
            (Some(version), None) => line = format!("{line} {version}"),
            _ => {}
        }
        match (self.problem, self.problem_code) {
            (Some(problem), Some(code)) => format!("{line}, {problem} {code}"),
            (Some(problem), None) => format!("{line}, {problem}"),
            (None, _) => format!("{line}, working"),
        }
    }
}

/// The `exclusive_hold` object of the status (the driver design §4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExclusiveHoldStatus {
    pub output: Option<&'static str>,
    pub input: Option<&'static str>,
}

/// The edition's word in the status.
const fn edition_key(edition: crossfx_core::audio_mode::Edition) -> &'static str {
    match edition {
        crossfx_core::audio_mode::Edition::Setup => "setup",
        crossfx_core::audio_mode::Edition::Msi => "msi",
        crossfx_core::audio_mode::Edition::Zip => "zip",
    }
}

/// The `audio_mode` object of the status and of `--watch`'s `audio_mode` event (the selector
/// design §7.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioModeStatus {
    /// The choice as `settings.toml` holds it: `auto`, `apo`, `cable`, `fxsound-crossfx`,
    /// `fxsound-other`, or a later version's value verbatim (which runs as `auto`).
    pub chosen: String,
    /// The entry CrossFX runs; `null` when none can run (notice E3).
    pub effective: Option<&'static str>,
    /// Why the chosen entry cannot run, by its reason code; `null` for `auto` and while the
    /// choice runs.
    pub reason: Option<&'static str>,
    /// `original_fxsound` while the effective entry's lane stands aside for the original FxSound;
    /// else `null`.
    pub waiting: Option<&'static str>,
    /// The four entries in the selector's order, each with whether it can run and why not.
    pub entries: Vec<AudioModeEntryStatus>,
}

/// One entry of [`AudioModeStatus::entries`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioModeEntryStatus {
    /// `apo`, `cable`, `fxsound-crossfx` or `fxsound-other`.
    pub id: &'static str,
    pub available: bool,
    /// The reason code when it is not available, else `null`.
    pub reason: Option<&'static str>,
}

impl AudioModeStatus {
    /// `resolution` as the status says it, `waiting` the original FxSound's stand-aside.
    #[must_use]
    pub fn of(resolution: &crossfx_core::audio_mode::Resolution, waiting: bool) -> Self {
        Self {
            chosen: resolution.chosen.key().to_owned(),
            effective: resolution
                .effective
                .map(crossfx_core::audio_mode::Entry::key),
            reason: resolution
                .unavailable
                .map(|unavailable| unavailable.reason.code()),
            waiting: waiting.then_some("original_fxsound"),
            entries: resolution
                .entries
                .iter()
                .map(|status| AudioModeEntryStatus {
                    id: status.entry.key(),
                    available: status.available(),
                    reason: status.reason.map(crossfx_core::audio_mode::Reason::code),
                })
                .collect(),
        }
    }

    /// The text `--status` line's value: `fxsound-crossfx (auto)`, with `, unavailable: <reason>`
    /// for a choice that cannot run and `, waiting: original_fxsound` while the lane stands aside;
    /// `none` for the entry when none runs.
    #[must_use]
    pub fn line(&self) -> String {
        let mut line = format!("{} ({})", self.effective.unwrap_or("none"), self.chosen);
        if let Some(reason) = self.reason {
            line.push_str(", unavailable: ");
            line.push_str(reason);
        }
        if let Some(waiting) = self.waiting {
            line.push_str(", waiting: ");
            line.push_str(waiting);
        }
        line
    }
}

/// The `audio_input` object of `--status --json` and `--watch` (1.2.1): the microphone's
/// independent choice and path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioInputStatus {
    /// The saved choice: `auto`, `apo`, `cable`, or a later version's value verbatim.
    pub chosen: String,
    /// `apo`, `cable` or `none`.
    pub path: &'static str,
    /// The entry actually used (`apo`/`cable`), or `null` for a `none` path.
    pub effective: Option<&'static str>,
    /// The set-up target (`apo` while the capture APO is being set up), or `null`.
    pub intended: Option<&'static str>,
    /// The honest reason code of a `none` path, or `null`.
    pub state: Option<&'static str>,
    /// The explicit choice that fell back to `auto` without it, with its reason; `null` otherwise.
    pub unavailable: Option<AudioInputUnavailableStatus>,
    /// Both entries in the selector's order.
    pub entries: Vec<AudioInputEntryStatus>,
    /// A capture APO registration (COM/list/pending) exists.
    pub capture_registered: bool,
    /// A capture registration waits for its Audiosrv restart.
    pub capture_pending: bool,
}

/// An explicit input choice that cannot run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioInputUnavailableStatus {
    /// `apo` or `cable`.
    pub id: &'static str,
    /// The reason code.
    pub reason: &'static str,
}

/// One input entry in [`AudioInputStatus::entries`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioInputEntryStatus {
    /// `apo` or `cable`.
    pub id: &'static str,
    pub available: bool,
    pub reason: Option<&'static str>,
}

impl AudioInputStatus {
    /// `resolution` as status/JSON says it.
    #[must_use]
    pub fn of(resolution: &crossfx_core::audio_mode::InputResolution) -> Self {
        use crossfx_core::audio_mode::{InputEntry, InputPath};
        let path = resolution.path;
        let effective = match path {
            InputPath::Apo => Some(InputEntry::Apo.key()),
            InputPath::Cable => Some(InputEntry::Cable.key()),
            InputPath::None(_) => None,
        };
        Self {
            chosen: resolution.chosen.key().to_owned(),
            path: path.key(),
            effective,
            intended: resolution.intended.map(InputEntry::key),
            state: path.reason().map(|reason| reason.code()),
            unavailable: resolution
                .unavailable
                .map(|unavailable| AudioInputUnavailableStatus {
                    id: unavailable.entry.key(),
                    reason: unavailable.reason.code(),
                }),
            entries: resolution
                .entries
                .iter()
                .map(|status| AudioInputEntryStatus {
                    id: status.entry.key(),
                    available: status.available(),
                    reason: status.reason.map(|reason| reason.code()),
                })
                .collect(),
            capture_registered: resolution.facts.capture_registered,
            capture_pending: resolution.facts.capture_pending,
        }
    }

    /// The text `--status` line's value: `apo (auto)`, `none (apo), state: not_set_up`, with
    /// `, unavailable: <id> <reason>` when an explicit choice fell back.
    #[must_use]
    pub fn line(&self) -> String {
        let mut line = format!("{} ({})", self.path, self.chosen);
        if let Some(state) = self.state {
            line.push_str(", state: ");
            line.push_str(state);
        }
        if let Some(unavailable) = &self.unavailable {
            line.push_str(&format!(
                ", unavailable: {} {}",
                unavailable.id, unavailable.reason
            ));
        }
        line
    }
}

/// The `apo` object of the status and `--watch`'s `apo` event (rev 4 R4-D42): `{ "shipped": false }`
/// only in a build without the APO, otherwise the registration facts, the state, the helper's
/// record fields, the heartbeat and its freshness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApoStatus {
    /// Whether this build ships the APO.
    pub shipped: bool,
    /// The rest, present only in a build that ships it.
    pub details: Option<ApoStatusDetails>,
}

/// The fields of [`ApoStatus`] when the APO ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApoStatusDetails {
    /// COM/AudioEngine/DLL/context and at least one listed eligible endpoint.
    pub registered: bool,
    /// `EngineState\RemovedByUser = 1`.
    pub removed_by_user: bool,
    /// The reason code of entry 1, or `usable`.
    pub state: String,
    /// The render slot: always `efx` in 1.2.0.
    pub render_slot: &'static str,
    /// The build's default-on constant (`APO_DEFAULT_ON`).
    pub default_on: bool,
    /// `EngineState\RegisteredBy`, or `null` when absent/unreadable.
    pub registered_by: Option<String>,
    /// `EngineState\PendingRemoval = 1`.
    pub pending_removal: bool,
    /// The latest heartbeat, or `null` when none was read (or no snapshot yet).
    pub heartbeat: Option<ApoHeartbeatStatus>,
    /// Whether the snapshot's heartbeat is fresh (false without a snapshot).
    pub fresh: bool,
    /// The capture APO ("CrossFX microphone") status (`apo.microphone`): `null` only when this
    /// build has no capture APO (`MIC_APO == None`); additive under schema 1.
    pub microphone: Option<ApoMicrophoneStatus>,
}

/// The `apo.microphone` object of `--status --json` (plan 3.2, schema 1 additive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApoMicrophoneStatus {
    /// `cable`, `apo` or `none`.
    pub path: String,
    /// The selected microphone's endpoint id, or `null`.
    pub endpoint: Option<String>,
    /// Endpoint reason code or `engaged`/`disengaged`/`not_set_up`/`not_registered`/`not_loaded`/
    /// `unsupported_format`/`out_of_memory`/`reference_format`; `null` outside `path = "apo"`
    /// (selector design 7.8: only the `apo` path shows the endpoint's state).
    pub state: Option<String>,
    /// The echo reference endpoint's friendly name when the heartbeat names it.
    pub reference: Option<String>,
    /// Presence verdict (`unknown`, `absent`, `removed`, `heard`) or `null`.
    pub echo: Option<String>,
    /// Whether the presence test holds the makeup cap, or `null`.
    pub cap_held: Option<bool>,
    /// Reference packets accepted, or `null`.
    pub reference_packets: Option<u64>,
    /// Whether the microphone supports RAW processing, or `null` when unknown.
    pub raw_supported: Option<bool>,
    /// The latest capture heartbeat, or `null`.
    pub heartbeat: Option<ApoCaptureHeartbeatStatus>,
    /// Whether the heartbeat is fresh.
    pub fresh: bool,
    /// Where the live meters come from while they are read, by the microphone's page in sight or a
    /// `--watch --meters` stream (which knows `off`, `waiting`, `live`, `old_effect` and `held_before`): `off`, `waiting`,
    /// `live` (another program records), `listening` (CrossFX keeps the microphone open for them),
    /// `old_effect`, `held_before` (a program had it open before the processing was switched on),
    /// `denied`, `in_use`, `no_microphone` or `no_answer`; `null` outside
    /// `path = "apo"`.
    pub meters: Option<&'static str>,
    /// How the echo reference meets the microphone, or `null` without live meters.
    pub alignment: Option<ApoAlignmentStatus>,
}

/// How the packets of the echo reference and of the microphone meet in the capture effect
/// ([`crossfx_core::apo::CaptureAlignment`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApoAlignmentStatus {
    /// Whether Windows' time stamps of both streams are used, rather than the time of arrival.
    pub stamps_used: bool,
    pub mic_age_us: i32,
    pub reference_age_us: i32,
    pub packets: u64,
    pub gap_frames: u64,
    pub late_frames: u64,
    pub dropped_frames: u64,
    pub jumps: u64,
    /// The delay of the echo the canceller works with, in ms: the one it found, or before that the
    /// one it started from. `null` while echo cancellation is off, and from an effect before 1.3.1.
    pub delay_ms: Option<u32>,
}

impl ApoAlignmentStatus {
    fn of(alignment: &crossfx_core::apo::CaptureAlignment) -> Self {
        Self {
            stamps_used: alignment.stamps_used,
            mic_age_us: alignment.mic_age_us,
            reference_age_us: alignment.reference_age_us,
            packets: alignment.packets,
            gap_frames: alignment.gap_frames,
            late_frames: alignment.late_frames,
            dropped_frames: alignment.dropped_frames,
            jumps: alignment.jumps,
            delay_ms: alignment.delay_ms,
        }
    }
}

/// The capture heartbeat fields of the status (plan 3.2), named as the 620-byte `CFXJ` carries
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApoCaptureHeartbeatStatus {
    pub pid: u32,
    pub lock_serial: u32,
    pub mode: u32,
    pub applied_generation: u32,
    pub applied_major: u16,
    pub applied_minor: u16,
    /// `processing`, `pass_through`, `disengaged`, `unsupported_format`, `out_of_memory`,
    /// `fxsound_endpoint` or `reference_format`.
    pub state: &'static str,
    pub sample_rate: u32,
    pub channels: u32,
    pub echo_cancel: bool,
    /// Reference endpoint id (UTF-16 decoded).
    pub reference_id: String,
    /// `unknown`, `absent`, `removed` or `heard`.
    pub echo_verdict: &'static str,
    pub cap_held: bool,
    pub reference_packets: u64,
    pub frames_total: u64,
    pub processed_frames: u64,
    pub written_at: u64,
    pub budget_left_frames: u64,
}

impl ApoCaptureHeartbeatStatus {
    /// Map a decoded capture heartbeat to its status object.
    #[must_use]
    pub fn of(heartbeat: &crossfx_core::apo::ApoCaptureHeartbeat) -> Self {
        use crossfx_core::apo::ApoAckState;
        let state = match heartbeat.state {
            ApoAckState::Processing => "processing",
            ApoAckState::PassThrough => "pass_through",
            ApoAckState::Disengaged => "disengaged",
            ApoAckState::UnsupportedFormat => "unsupported_format",
            ApoAckState::OutOfMemory => "out_of_memory",
            ApoAckState::FxSoundEndpoint => "fxsound_endpoint",
            ApoAckState::ReferenceFormat => "reference_format",
        };
        Self {
            pid: heartbeat.pid,
            lock_serial: heartbeat.lock_serial,
            mode: heartbeat.mode,
            applied_generation: heartbeat.applied_generation,
            applied_major: heartbeat.applied_major,
            applied_minor: heartbeat.applied_minor,
            state,
            sample_rate: heartbeat.sample_rate,
            channels: heartbeat.channels,
            echo_cancel: heartbeat.echo_cancel,
            reference_id: heartbeat.reference_id_text(),
            echo_verdict: heartbeat.echo_verdict.label(),
            cap_held: heartbeat.cap_held,
            reference_packets: heartbeat.ref_packets,
            frames_total: heartbeat.frames_total,
            processed_frames: heartbeat.processed_frames,
            written_at: heartbeat.written_at,
            budget_left_frames: heartbeat.budget_left_frames,
        }
    }
}

impl ApoMicrophoneStatus {
    /// Map the app's latest engine snapshot (or the pre-snapshot default) to the public status
    /// object. Only `path = "apo"` exposes the endpoint and its state/reference/echo/heartbeat;
    /// cable and none keep the full snapshot internal for the UI and due policy, and the public
    /// object carries `null`/false for every other field (selector design 7.8).
    #[must_use]
    pub fn of(snapshot: Option<&crossfx_core::apo::ApoMicrophoneSnapshot>) -> Self {
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        let default = ApoMicrophoneSnapshot {
            path: "none".to_owned(),
            state: "needs_cable".to_owned(),
            reason: Some("needs_cable".to_owned()),
            ..ApoMicrophoneSnapshot::default()
        };
        let snapshot = snapshot.unwrap_or(&default);
        let apo = snapshot.path == "apo";
        Self {
            path: snapshot.path.clone(),
            endpoint: apo.then(|| snapshot.endpoint.clone()).flatten(),
            state: apo.then(|| snapshot.state.clone()),
            reference: apo.then(|| snapshot.reference.clone()).flatten(),
            echo: apo.then(|| snapshot.echo.clone()).flatten(),
            cap_held: apo.then_some(snapshot.cap_held).flatten(),
            reference_packets: apo.then_some(snapshot.reference_packets).flatten(),
            raw_supported: apo.then_some(snapshot.raw_supported).flatten(),
            heartbeat: apo
                .then(|| {
                    snapshot
                        .heartbeat
                        .as_ref()
                        .map(ApoCaptureHeartbeatStatus::of)
                })
                .flatten(),
            fresh: apo && snapshot.fresh,
            meters: apo.then(|| snapshot.meters.label()),
            alignment: snapshot
                .alignment
                .as_ref()
                .filter(|_| apo)
                .map(ApoAlignmentStatus::of),
        }
    }
}

/// The public `apo.microphone` object for the build's `shipped` flag: `None` (JSON `null`)
/// when the build has no capture APO (`mic_apo = none`).
#[must_use]
pub(crate) fn apo_microphone_status(
    snapshot: Option<&crossfx_core::apo::ApoMicrophoneSnapshot>,
    shipped: bool,
) -> Option<ApoMicrophoneStatus> {
    shipped.then(|| ApoMicrophoneStatus::of(snapshot))
}

/// The heartbeat fields of the status, named 1:1 as the 80-byte heartbeat of rev 4 carries them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApoHeartbeatStatus {
    pub pid: u32,
    pub lock_serial: u32,
    pub mode: u32,
    pub applied_generation: u32,
    pub applied_major: u16,
    pub applied_minor: u16,
    /// `processing`, `pass_through`, `disengaged`, `unsupported_format`, `out_of_memory` or
    /// `fxsound_endpoint`.
    pub state: &'static str,
    pub sample_rate: u32,
    pub channels: u32,
    pub frames_total: u64,
    pub processed_frames: u64,
    pub written_at: u64,
    pub budget_left_frames: u64,
}

impl ApoHeartbeatStatus {
    /// Map a decoded heartbeat to its status object.
    #[must_use]
    pub fn of(heartbeat: &crossfx_core::apo::ApoHeartbeat) -> Self {
        use crossfx_core::apo::ApoAckState;
        let state = match heartbeat.state {
            ApoAckState::Processing => "processing",
            ApoAckState::PassThrough => "pass_through",
            ApoAckState::Disengaged => "disengaged",
            ApoAckState::UnsupportedFormat => "unsupported_format",
            ApoAckState::OutOfMemory => "out_of_memory",
            ApoAckState::FxSoundEndpoint => "fxsound_endpoint",
            ApoAckState::ReferenceFormat => "reference_format",
        };
        Self {
            pid: heartbeat.pid,
            lock_serial: heartbeat.lock_serial,
            mode: heartbeat.mode,
            applied_generation: heartbeat.applied_generation,
            applied_major: heartbeat.applied_major,
            applied_minor: heartbeat.applied_minor,
            state,
            sample_rate: heartbeat.sample_rate,
            channels: heartbeat.channels,
            frames_total: heartbeat.frames_total,
            processed_frames: heartbeat.processed_frames,
            written_at: heartbeat.written_at,
            budget_left_frames: heartbeat.budget_left_frames,
        }
    }
}

impl ApoStatus {
    /// This build's status for `app`: `{"shipped": false}` when [`crossfx_core::apo::APO_SHIPPED`]
    /// is false; otherwise the resolver's facts, the helper's readable record and the latest
    /// engine snapshot (no snapshot: `heartbeat = null`, `fresh = false`).
    #[must_use]
    pub fn of(app: &App) -> Self {
        use crossfx_core::apo::{APO_DEFAULT_ON, APO_SHIPPED};
        use crossfx_core::audio_mode::{Entry, Reason};
        if !APO_SHIPPED {
            return Self {
                shipped: false,
                details: None,
            };
        }
        let resolution = app.audio_mode();
        let (registered, removed_by_user, state, default_on) = match resolution {
            Some(resolution) => {
                let facts = resolution.facts.apo;
                let reason = resolution.status(Entry::Apo).reason.map(Reason::code);
                (
                    facts.registered,
                    facts.removed_by_user,
                    reason.unwrap_or("usable").to_owned(),
                    facts.default_on,
                )
            }
            // Before the engine has first resolved: nothing registered yet on a shipping build.
            None => (false, false, "not_set_up".to_owned(), APO_DEFAULT_ON),
        };
        let record = app.apo_record_info();
        let snapshot = app.apo_snapshot();
        let heartbeat = snapshot
            .and_then(|snapshot| snapshot.heartbeat.as_ref())
            .map(ApoHeartbeatStatus::of);
        let fresh = snapshot.is_some_and(|snapshot| snapshot.fresh) && heartbeat.is_some();
        let microphone = apo_microphone_status(
            app.apo_microphone_snapshot(),
            crossfx_core::apo::MIC_APO.shipped(),
        );
        Self {
            shipped: true,
            details: Some(ApoStatusDetails {
                registered,
                removed_by_user,
                state,
                render_slot: "efx",
                default_on,
                registered_by: record.registered_by.clone(),
                pending_removal: record.pending_removal,
                heartbeat,
                fresh,
                microphone,
            }),
        }
    }

    /// The state word of the text `--status` line: the reason code or `usable`; `not_set_up`
    /// before the resolver spoke; `not_in_this_version` for a build without the APO.
    #[must_use]
    pub fn state(&self) -> &str {
        match (&self.shipped, &self.details) {
            (true, Some(details)) => &details.state,
            _ => "not_in_this_version",
        }
    }

    /// The values compared for `--watch`: exactly the serialized `apo` object's fields, except
    /// `frames_total`, `processed_frames` and the renewal-only `applied_generation`/`written_at`
    /// (the RT lease's budget is compared as live or expired only, `budget_left_frames != 0`).
    /// Non-renewal applied changes are detected through the snapshot's
    /// `applied_change_generation`, which moves only for engage/parameter/event/disengage writes
    /// and never for a 2 s lease renewal; snapshot-only fields that are not serialized
    /// (`processing`, `engaged`, `target`, `load_failed`) are not compared, so an event is never
    /// emitted with a byte-identical object.
    #[must_use]
    pub(crate) fn watch_key(
        &self,
        snapshot: Option<&crossfx_core::apo::ApoStatusSnapshot>,
    ) -> ApoWatchKey {
        if !self.shipped {
            return ApoWatchKey::NotShipped;
        }
        let Some(details) = &self.details else {
            return ApoWatchKey::NotShipped;
        };
        ApoWatchKey::Shipped(Box::new(ApoWatchDetails {
            registered: details.registered,
            removed_by_user: details.removed_by_user,
            state: details.state.clone(),
            render_slot: details.render_slot,
            default_on: details.default_on,
            registered_by: details.registered_by.clone(),
            pending_removal: details.pending_removal,
            fresh: details.fresh,
            heartbeat: details
                .heartbeat
                .as_ref()
                .map(|heartbeat| ApoWatchHeartbeat {
                    pid: heartbeat.pid,
                    lock_serial: heartbeat.lock_serial,
                    mode: heartbeat.mode,
                    applied_major: heartbeat.applied_major,
                    applied_minor: heartbeat.applied_minor,
                    state: heartbeat.state,
                    sample_rate: heartbeat.sample_rate,
                    channels: heartbeat.channels,
                    budget_live: heartbeat.budget_left_frames != 0,
                }),
            applied_change_generation: snapshot
                .map_or(0, |snapshot| snapshot.applied_change_generation),
            microphone: details
                .microphone
                .as_ref()
                .map(|microphone| ApoWatchMicrophone {
                    path: microphone.path.clone(),
                    endpoint: microphone.endpoint.clone(),
                    state: microphone.state.clone(),
                    reference: microphone.reference.clone(),
                    echo: microphone.echo.clone(),
                    cap_held: microphone.cap_held,
                    raw_supported: microphone.raw_supported,
                    fresh: microphone.fresh,
                    meters: microphone.meters,
                    heartbeat: microphone.heartbeat.as_ref().map(|heartbeat| {
                        ApoWatchCaptureHeartbeat {
                            pid: heartbeat.pid,
                            lock_serial: heartbeat.lock_serial,
                            mode: heartbeat.mode,
                            applied_major: heartbeat.applied_major,
                            applied_minor: heartbeat.applied_minor,
                            state: heartbeat.state,
                            sample_rate: heartbeat.sample_rate,
                            channels: heartbeat.channels,
                            echo_cancel: heartbeat.echo_cancel,
                            reference_id: heartbeat.reference_id.clone(),
                            echo_verdict: heartbeat.echo_verdict,
                            cap_held: heartbeat.cap_held,
                            budget_live: heartbeat.budget_left_frames != 0,
                        }
                    }),
                }),
        }))
    }

    /// The status object's own fields for an event: shipped, and the details' fields in the
    /// documented order when it ships.
    #[must_use]
    pub(crate) fn event_fields(&self) -> Vec<(&'static str, Value)> {
        let Some(details) = &self.details else {
            return vec![("shipped", Value::from(self.shipped))];
        };
        vec![
            ("shipped", Value::from(self.shipped)),
            ("registered", Value::from(details.registered)),
            ("removed_by_user", Value::from(details.removed_by_user)),
            ("state", Value::from(details.state.as_str())),
            ("render_slot", Value::from(details.render_slot)),
            ("default_on", Value::from(details.default_on)),
            (
                "registered_by",
                details
                    .registered_by
                    .as_deref()
                    .map_or(Value::Null, Value::from),
            ),
            ("pending_removal", Value::from(details.pending_removal)),
            (
                "heartbeat",
                details.heartbeat.as_ref().map_or(Value::Null, |heartbeat| {
                    serde_json::to_value(heartbeat).unwrap_or(Value::Null)
                }),
            ),
            ("fresh", Value::from(details.fresh)),
            (
                "microphone",
                details
                    .microphone
                    .as_ref()
                    .map_or(Value::Null, |microphone| {
                        serde_json::to_value(microphone).unwrap_or(Value::Null)
                    }),
            ),
        ]
    }
}

impl Serialize for ApoStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap as _;
        let Some(details) = &self.details else {
            let mut map = serializer.serialize_map(Some(1))?;
            map.serialize_entry("shipped", &self.shipped)?;
            return map.end();
        };
        let mut map = serializer.serialize_map(Some(11))?;
        map.serialize_entry("shipped", &self.shipped)?;
        map.serialize_entry("registered", &details.registered)?;
        map.serialize_entry("removed_by_user", &details.removed_by_user)?;
        map.serialize_entry("state", &details.state)?;
        map.serialize_entry("render_slot", &details.render_slot)?;
        map.serialize_entry("default_on", &details.default_on)?;
        map.serialize_entry("registered_by", &details.registered_by)?;
        map.serialize_entry("pending_removal", &details.pending_removal)?;
        map.serialize_entry("heartbeat", &details.heartbeat)?;
        map.serialize_entry("fresh", &details.fresh)?;
        map.serialize_entry("microphone", &details.microphone)?;
        map.end()
    }
}

/// What `--watch` compares for the `apo` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApoWatchKey {
    /// A build without the APO: `{"shipped": false}` never changes.
    NotShipped,
    /// A shipping build: every field except the excluded ones.
    Shipped(Box<ApoWatchDetails>),
}

/// The compared fields of a shipping build's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApoWatchDetails {
    registered: bool,
    removed_by_user: bool,
    state: String,
    render_slot: &'static str,
    default_on: bool,
    registered_by: Option<String>,
    pending_removal: bool,
    fresh: bool,
    heartbeat: Option<ApoWatchHeartbeat>,
    applied_change_generation: u32,
    microphone: Option<ApoWatchMicrophone>,
}

/// The compared fields of `apo.microphone`: path, endpoint, state, reference, echo, cap, RAW
/// support, freshness and the live meters' state (exactly the changes `--watch` must emit on); the heartbeat's identity
/// and state, not the moving frames, renewal generation, timestamp or packet count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApoWatchMicrophone {
    path: String,
    endpoint: Option<String>,
    state: Option<String>,
    reference: Option<String>,
    echo: Option<String>,
    cap_held: Option<bool>,
    raw_supported: Option<bool>,
    fresh: bool,
    meters: Option<&'static str>,
    heartbeat: Option<ApoWatchCaptureHeartbeat>,
}

/// The compared fields of the capture heartbeat: identity, state, format, reference, echo,
/// presence cap and budget liveness; not frames, packets, renewal generation or timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApoWatchCaptureHeartbeat {
    pid: u32,
    lock_serial: u32,
    mode: u32,
    applied_major: u16,
    applied_minor: u16,
    state: &'static str,
    sample_rate: u32,
    channels: u32,
    echo_cancel: bool,
    reference_id: String,
    echo_verdict: &'static str,
    cap_held: bool,
    budget_live: bool,
}

/// The compared fields of the heartbeat: presence, identity, state, format and whether the lease
/// budget is live; not the moving frames, generation, timestamp or the exact budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApoWatchHeartbeat {
    pid: u32,
    lock_serial: u32,
    mode: u32,
    applied_major: u16,
    applied_minor: u16,
    state: &'static str,
    sample_rate: u32,
    channels: u32,
    budget_live: bool,
}

/// The rates of the three rate modes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SpeedRatesStatus {
    pub slowed: f64,
    pub speed: f64,
    pub slowed_reverb: f64,
}

/// The `speed_mode` object of the status (design §5.4). Never a secret or a link: `browser.key`
/// only says that the script's secrets exist.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpeedModeStatus {
    /// The selected mode: `original`, `slowed`, `speed` or `slowed_reverb`.
    pub mode: &'static str,
    /// The mode in effect: `original` with the power off or the modes hidden.
    pub effective: &'static str,
    /// The modes are hidden: «Like the original FxSound LLC» = Everything, or the user's opt-out.
    pub hidden: bool,
    /// The mode is remembered across restarts.
    pub remember: bool,
    /// The selected mode's rate; `null` for Normal.
    pub rate: Option<f64>,
    pub rates: SpeedRatesStatus,
    /// The reverb's strength, per cent, in every mode that has it.
    pub reverb_strength: u8,
    /// `off`, `waiting`, `on`, `in_page` or `unavailable`.
    pub reverb: &'static str,
    /// `original_fxsound`, `no_output_lane`, `browser_not_on_lane`, `power_off`, or `null`.
    pub reverb_reason: Option<&'static str>,
    /// `env` while `CROSSFX_HALL_TUNE` overrides the Hall's tuning; `null` otherwise.
    pub reverb_tune: Option<&'static str>,
    /// Normal and Speed have the reverb too (1.3.0, as everything down to `page_tools`).
    pub reverb_in_normal: bool,
    pub reverb_in_speed: bool,
    /// «Keep the original pitch».
    pub keep_pitch: bool,
    /// «Wider speed range (0.25×–4×)».
    pub wide_range: bool,
    /// How many rules for sites act while the power is on, and how many more the settings file has
    /// that do not (not supported by this version, a second one for a site, beyond the limit).
    /// Never their sites: a status goes into bug reports.
    pub site_rules: usize,
    pub site_rules_ignored: usize,
    pub page_tools: PageToolsStatus,
    pub browser: crate::browser::BrowserStatus,
}

/// The `speed_mode.page_tools` object of the status: what the browser script adds to a page with a
/// player.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageToolsStatus {
    /// The CFX badge.
    pub badge: bool,
    /// The speed while the Hold key is down.
    pub hold_rate: f64,
    /// The keys that work, by what they do: `slower`, `faster`, `reset`, `hold`, `loop`.
    pub keys: std::collections::BTreeMap<&'static str, String>,
}

impl PageToolsStatus {
    fn of(tools: &crossfx_core::PageTools) -> Self {
        Self {
            badge: tools.badge(),
            hold_rate: tools.hold_rate(),
            keys: tools
                .keys()
                .map(|(action, key)| (action.key(), key.to_string()))
                .collect(),
        }
    }
}

impl SpeedModeStatus {
    /// The controller's speed modes as they are now.
    #[must_use]
    pub fn of(app: &App) -> Self {
        let settings = app.settings();
        let rates = settings.speed_rates();
        let (reverb, reason) = app.reverb_state();
        let site_rules = settings.speed_site_rules.active().count();
        Self {
            mode: app.speed_mode().key(),
            effective: app.effective_speed_mode().key(),
            hidden: app.speed_modes_hidden(),
            remember: settings.speed_mode_remember,
            rate: rates.rate(app.speed_mode()),
            rates: SpeedRatesStatus {
                slowed: rates.slowed,
                speed: rates.speed,
                slowed_reverb: rates.slowed_reverb,
            },
            reverb_strength: settings.reverb_strength().percent(),
            reverb: reverb.key(),
            reverb_reason: reason.map(crate::app::ReverbReason::key),
            reverb_tune: crossfx_core::reverb::HallTuning::from_env().map(|_| "env"),
            reverb_in_normal: settings.speed_reverb_in_normal,
            reverb_in_speed: settings.speed_reverb_in_speed,
            keep_pitch: settings.speed_keep_pitch,
            wide_range: settings.speed_wide_range,
            site_rules,
            site_rules_ignored: settings.speed_site_rules.as_slice().len() - site_rules,
            page_tools: PageToolsStatus::of(&settings.page_tools),
            browser: app.browser_status(),
        }
    }

    /// The additions of 1.3.0 that are on, as the text line names them.
    fn additions(&self) -> Vec<String> {
        let mut said = Vec::new();
        for (on, name) in [
            (self.reverb_in_normal, "reverb in normal"),
            (self.reverb_in_speed, "reverb in speed"),
            (self.keep_pitch, "pitch kept"),
            (self.wide_range, "wide range"),
            (self.page_tools.badge, "page badge"),
        ] {
            if on {
                said.push(name.to_owned());
            }
        }
        for (count, name) in [
            (self.page_tools.keys.len(), "page keys"),
            (self.site_rules, "site rules"),
            (self.site_rules_ignored, "site rules ignored"),
        ] {
            if count > 0 {
                said.push(format!("{name} {count}"));
            }
        }
        said
    }

    /// The text `--status` line (design §5.4), when the mode is not Normal, a script was seen or
    /// any of the additions is on.
    #[must_use]
    pub fn line(&self) -> Option<String> {
        let additions = self.additions();
        if self.mode == crossfx_core::SpeedMode::Original.key()
            && self.browser.script_seen == 0
            && additions.is_empty()
        {
            return None;
        }
        let mut detail = Vec::new();
        if let Some(rate) = self.rate {
            detail.push(format!("{rate:.2}x"));
        }
        // Any other mode has the reverb only where the user asked for it, in it or by a rule.
        if self.mode == crossfx_core::SpeedMode::SlowedReverb.key()
            || self.reverb != crate::app::ReverbState::Off.key()
        {
            let reason = self
                .reverb_reason
                .map_or_else(String::new, |reason| format!(": {reason}"));
            detail.push(format!("reverb {}{reason}", self.reverb));
            detail.push(format!("strength {}%", self.reverb_strength));
        }
        if self.effective != self.mode {
            detail.push(format!("in effect {}", self.effective));
        }
        detail.extend(additions);
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(" ({})", detail.join(", "))
        };
        let browser = match (&self.browser.listening, &self.browser.error) {
            (Some(_), _) => format!(
                "browser: {} of {} frames playing, script {}{}",
                self.browser.playing,
                self.browser.frames,
                self.browser.script,
                if self.browser.script_silent {
                    ", the script does not answer"
                } else {
                    ""
                }
            ),
            (None, Some(error)) => format!("browser: not listening, {error}"),
            (None, None) => "browser: not listening".to_owned(),
        };
        Some(format!("speed_mode: {}{detail}, {browser}", self.mode))
    }
}

/// A value on a control's own scale, as the document prints it: exactly, and a whole number
/// without a fraction.
///
/// A reader that decodes a level into an integer — Go's `encoding/json` into an `int`, for one —
/// rejects `7.0`, and the original prints the levels as they are, so `--set_effect=bass:7.5`
/// reads back as `7.5` (review item U14). So a whole number goes out as `7`, which both kinds of
/// reader take, and anything else as the shortest decimal of the `f32` the controller holds rather
/// than the noise of its widening (`0.93_f32 as f64` is `0.9300000071525574`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level(pub f32);

impl Level {
    /// The whole number this is, if it is one.
    fn whole(self) -> Option<i64> {
        // Far inside `i64` and exact in `f32`; no control's scale comes near it.
        const LIMIT: f32 = 16_777_216.0;
        (self.0.is_finite() && self.0.fract() == 0.0 && self.0.abs() <= LIMIT)
            .then_some(self.0 as i64)
    }
}

impl Serialize for Level {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.whole() {
            Some(whole) => serializer.serialize_i64(whole),
            None => serializer.serialize_f64(exact(self.0)),
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.whole() {
            Some(whole) => write!(f, "{whole}"),
            None => write!(f, "{}", exact(self.0)),
        }
    }
}

/// `value` as the `f64` whose shortest decimal is the `f32`'s own, and `0` for what JSON cannot
/// carry.
pub(crate) fn exact(value: f32) -> f64 {
    if value.is_finite() {
        value.to_string().parse().unwrap_or(0.0)
    } else {
        0.0
    }
}

/// The five effect sliders, on their `0..=10` scale: CrossFX's names, the ones the `--status`
/// lines use, then the original's names for the two it calls otherwise
/// (`FxController.cpp:666-670`), with the same values. `--set_effect` takes either.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EffectLevels {
    pub fidelity: Level,
    pub ambience: Level,
    pub surround: Level,
    pub dynamic_boost: Level,
    pub bass: Level,
    /// `fidelity`, by the original's name.
    pub clarity: Level,
    /// `dynamic_boost`, by the original's name.
    pub dynamicboost: Level,
}

/// One lane's presets, split as the original splits them (`FxController.cpp:616-634`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PresetLists {
    pub built_in: Vec<PresetStatus>,
    pub user_defined: Vec<PresetStatus>,
}

/// One preset: its name and whether it carries unsaved changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PresetStatus {
    pub name: String,
    pub modified: bool,
}

/// One device a lane can be attached to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceStatus {
    /// What `--output`/`--input` and the settings file take.
    pub node_name: String,
    /// What the window's combo shows; the one last seen for a device that is not present.
    pub description: String,
    /// Whether PipeWire has the device now.
    pub present: bool,
}

/// The original's `equalizer` block (`FxController.cpp:647-663`), for the edit direction.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Equalizer {
    pub num_bands: usize,
    /// dB.
    pub master_gain: Level,
    pub volume_leveling: f64,
    pub filter_q: f64,
    /// dB, negative to the left.
    pub balance: Level,
    pub bands: Vec<BandStatus>,
}

/// One equalizer band, with the range its frequency can be tuned over — what the original's
/// frequency slider allows (`GraphicEqGet.cpp:105-168`), which its `printStatus` leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BandStatus {
    pub index: usize,
    /// Hz.
    pub frequency: f64,
    /// dB.
    pub gain: f64,
    /// Hz.
    pub min_frequency: f64,
    /// Hz.
    pub max_frequency: f64,
}

/// The echo canceller in the status document. `on` and `running` are schema 1's first keys; the
/// rest came with Windows' own canceller (1.1.0) and are added, never renamed. The canceller's
/// findings are those of the engine's last [`crossfx_core::messages::EchoCancelStats`], sent once
/// a second while it runs (Windows): `null`, `false` and 0 while it does not, and always on Linux,
/// whose PipeWire module reports none of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EchoCancelStatus {
    /// Asked for in Settings.
    pub on: bool,
    /// The canceller runs: PipeWire's module is loaded and its source is present (Linux), or the
    /// microphone lane runs with the canceller fed by a far-end loopback (Windows).
    pub running: bool,
    /// Why it does not run while asked for, in the engine's own words; empty when there is
    /// nothing to say.
    pub detail: String,
    /// The playback device the far end is taken from, by its name.
    pub far_end: Option<String>,
    /// Why that one: `"echo reference"` (the user's pick), `"call application"`, `"output
    /// lane"`, `"communications default"`, `"default device"` or `"last output device"`.
    pub far_end_from: Option<String>,
    /// Three judged seconds in a row heard an echo and found it left in: the failure a report is
    /// read for.
    pub echo_left: bool,
    /// The microphone follows the far end at the echo's delay (most of the last five judged
    /// seconds); `null` until a second is judged.
    pub echo_heard: Option<bool>,
    /// Energy into the canceller over energy out of it on the last judged second with an echo
    /// heard, dB; capped by what the echo stands over the noise floor.
    pub removed_db: Option<f64>,
    /// While an echo is heard: what is left of it is no louder than the noise around it.
    pub echo_removed: Option<bool>,
    /// The voice chain's makeup gain is held down until the echo is known to be gone or absent.
    pub gain_capped: bool,
    /// The microphone's level in the far end's pauses, dBFS.
    pub floor_db: Option<f64>,
    /// AEC3's estimate of its linear filter's enhancement, dB: never "how much echo is left".
    pub erle_db: Option<f64>,
    /// The delay AEC3 found between the far end and its echo, ms.
    pub delay_ms: Option<u32>,
    /// AEC3's linear filter has converged, by its own estimate.
    pub converged: bool,
    /// `converged` latched.
    pub echo_found: bool,
    /// Samples that were not numbers, taken as silence.
    pub non_finite_samples: u64,
    /// The delay hint the canceller started from, ms: read against `delay_ms` while the far end
    /// sounds alone (AEC3 finds the echo from a hint about 30 ms early to 10 ms late).
    pub delay_hint_ms: Option<u32>,
    /// The far end's FIFO, which brings the loopback onto the microphone's clock; `null` while
    /// the canceller does not run.
    pub far_fifo: Option<FarFifoStatus>,
}

/// The Windows echo canceller's far-end FIFO in the status document
/// ([`crossfx_core::messages::EchoFarFifo`]): counted since the microphone's stream started.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FarFifoStatus {
    /// Loopback packets taken.
    pub packets: u64,
    /// Zeros put where a packet's stamp showed frames the endpoint lost.
    pub gap_frames: u64,
    /// Zeros made up for packets that came late.
    pub late_frames: u64,
    /// Far frames dropped.
    pub dropped_frames: u64,
    /// Times the FIFO jumped back to its fill.
    pub jumps: u64,
    /// Packets marked as following a gap in the loopback's data.
    pub discontinuities: u64,
    /// Times the far end went quiet after it had delivered.
    pub quiet_spells: u64,
    /// The drift control's rate offset, ppm (a tenth).
    pub ppm: f64,
    /// The fill as the drift control sees it, ms (a tenth).
    pub fill_ms: f64,
    /// The fill it holds: how far the far end is held behind the microphone, ms (a tenth).
    pub set_point_ms: f64,
}

impl FarFifoStatus {
    fn of(fifo: &crossfx_core::messages::EchoFarFifo) -> Self {
        let tenth = |x: f32| (f64::from(x) * 10.0).round() / 10.0;
        Self {
            packets: fifo.packets,
            gap_frames: fifo.gap_frames,
            late_frames: fifo.late_frames,
            dropped_frames: fifo.dropped_frames,
            jumps: fifo.jumps,
            discontinuities: fifo.discontinuities,
            quiet_spells: fifo.quiet_spells,
            ppm: tenth(fifo.ppm),
            fill_ms: tenth(fifo.fill_ms),
            set_point_ms: tenth(fifo.set_point_ms),
        }
    }
}

impl EchoCancelStatus {
    /// What `app` knows of its echo canceller.
    fn of(app: &App) -> Self {
        let state = &app.state;
        let stats = app
            .echo_cancel_stats()
            .filter(|_| state.echo_cancel_running);
        let tenth = |db: Option<f32>| db.map(|db| (f64::from(db) * 10.0).round() / 10.0);
        Self {
            on: state.echo_cancel_on,
            running: state.echo_cancel_running,
            detail: app.echo_cancel_detail().trim().to_owned(),
            far_end: stats.map(|s| s.far_end.clone()),
            far_end_from: stats.map(|s| s.far_end_from.clone()),
            echo_left: stats.is_some_and(|s| s.echo_left),
            echo_heard: stats.and_then(|s| s.echo_heard),
            removed_db: stats.and_then(|s| tenth(s.removed_db)),
            echo_removed: stats.and_then(|s| s.echo_removed),
            gain_capped: stats.is_some_and(|s| s.gain_capped),
            floor_db: stats.and_then(|s| tenth(s.floor_db)),
            erle_db: stats.and_then(|s| tenth(s.erle_db)),
            delay_ms: stats.and_then(|s| s.delay_ms),
            converged: stats.is_some_and(|s| s.converged),
            echo_found: stats.is_some_and(|s| s.echo_found),
            non_finite_samples: stats.map_or(0, |s| s.non_finite_samples),
            delay_hint_ms: stats.and_then(|s| s.delay_hint_ms),
            far_fifo: stats.map(|s| FarFifoStatus::of(&s.far_fifo)),
        }
    }

    /// The text `--status` line after `on, running`: while running with findings, `, far end
    /// <name>`, then `, removed <n> dB` (`removed -` until a judged second heard an echo, `no echo
    /// heard` when the last judged ones heard none), `, delay <n> ms` (`delay -` before AEC3 has
    /// one), `, hint <n> ms` (the delay hint it started from), and `, echo left` and `, gain
    /// capped` while they hold. Nothing otherwise.
    fn line_tail(&self) -> String {
        let Some(far_end) = self.far_end.as_deref().filter(|_| self.running) else {
            return String::new();
        };
        let removed = match (self.echo_heard, self.removed_db) {
            (Some(false), _) => "no echo heard".to_owned(),
            (_, Some(db)) => format!("removed {db:.1} dB"),
            _ => "removed -".to_owned(),
        };
        let delay = self
            .delay_ms
            .map_or_else(|| "delay -".to_owned(), |ms| format!("delay {ms} ms"));
        let mut tail = format!(", far end {far_end}, {removed}, {delay}");
        if let Some(hint) = self.delay_hint_ms {
            tail.push_str(&format!(", hint {hint} ms"));
        }
        if self.echo_left {
            tail.push_str(", echo left");
        }
        if self.gain_capped {
            tail.push_str(", gain capped");
        }
        tail
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EqStatus {
    pub enabled: bool,
    pub bands: usize,
    pub max_bands: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FormatStatus {
    pub sample_rate: u32,
    pub channels: u16,
}

/// How the ring between the two audio nodes is coping; cumulative since the stream was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RingStatus {
    pub dropped_frames: u64,
    pub underrun_frames: u64,
    pub resyncs: u64,
    pub format_mismatches: u64,
}

/// One lane's ring: [`RingStatus`]'s counters, this lane's alone whichever the edit direction is,
/// and what the Windows lanes add (1.1): the render device found empty, the jumps, and where the
/// drift control holds the ring now. The additions are always 0 on Linux, whose two nodes share a
/// clock.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LaneRingStatus {
    pub dropped_frames: u64,
    pub underrun_frames: u64,
    pub resyncs: u64,
    pub format_mismatches: u64,
    /// Times the render device was found with nothing left to play when the lane came to write.
    pub device_starved: u64,
    /// Times the ring jumped back to its fill, dropping its oldest frames (in `dropped_frames`).
    pub overflow_jumps: u64,
    /// The rate correction between the lane's two clocks now, ppm, to one decimal.
    pub drift_ppm: f64,
    /// The fill the drift control sees now, in frames; 0 while the lane is idle.
    pub fill_frames: u32,
    /// The fill it holds the ring at, in frames.
    pub target_frames: u32,
}

impl LaneRingStatus {
    fn of(audio: &crossfx_core::AudioStatus) -> Self {
        Self {
            dropped_frames: audio.dropped_frames,
            underrun_frames: audio.underrun_frames,
            resyncs: audio.resyncs,
            format_mismatches: audio.format_mismatches,
            device_starved: audio.device_starved,
            overflow_jumps: audio.overflow_jumps,
            drift_ppm: rounded(audio.drift_ppm, 1),
            fill_frames: audio.ring_fill_frames,
            target_frames: audio.ring_target_frames,
        }
    }
}

/// One lane: its device, its preset and whether it is processing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LaneStatus {
    /// Whether the lane has a device; `false` after `off`.
    pub enabled: bool,
    /// The device's description, `null` while the lane is detached or the list has not arrived.
    pub device: Option<String>,
    /// The device's `node.name`, which is what `--output`/`--input` and the settings file take.
    pub node_name: Option<String>,
    /// The lane's preset, by the name `--preset` takes (no `*`).
    pub preset: Option<String>,
    /// Whether that preset has unsaved changes.
    pub modified: bool,
    /// The application whose own preset is in force on Windows (`output` only), with its preset
    /// and the user's own; `null` when no rule is in force (item 3.6, design S §6.2).
    pub app_rule: Option<AppRuleStatus>,
    /// Whether the lane is processing audio right now.
    pub active: bool,
    /// Seconds of audio the lane has processed since CrossFX started; of an effect inside
    /// Windows, since its stream started.
    pub processed_secs: u64,
    /// The lane's own ring.
    pub ring: LaneRingStatus,
    /// The output calibration of the lane's device (AGENTS.md 3.13, design §5.6); the output lane
    /// only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationStatus>,
}

/// Whether the power off ends the output lane: on Windows, where the sound then goes straight to the
/// device. On Linux the lane stays, and what is still routed to it plays through the calibration's
/// stages.
pub(crate) const POWER_ENDS_THE_LANE: bool = cfg!(windows);

/// What the output lane's calibration does: `output.calibration` in `--status --json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalibrationStatus {
    /// Whether the settings keep a calibration for the device the lane plays on.
    pub saved: bool,
    /// The headphone profile's name, while one is switched on and usable.
    pub profile: Option<String>,
    /// Whether the profile really runs: not resting (power off, a rate below 32 kHz, "Hold to
    /// compare") and not set aside by the original's sound.
    pub profile_active: bool,
    /// The preamp the profile runs with at the lane's rate, dB.
    pub preamp_db: Option<f64>,
    /// Whether the speakers part plays: swap, polarity or a level.
    pub speakers_active: bool,
    /// The delays playing, ms by position, when the delay part plays; empty otherwise.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub delays: std::collections::BTreeMap<String, f32>,
    /// Whether the delay lines play.
    pub timing_active: bool,
    /// How many room cuts play; 0 when the room part rests or is off.
    pub room_cuts: usize,
    /// Whether the room bass stage lowers anything.
    pub room_active: bool,
    /// Whether the hearing check's gains play. That they do, and nothing of what they are: the
    /// result says something of the user's health, and a status is pasted into bug reports.
    pub hearing_active: bool,
    /// Whether the full-range response plays.
    pub response_active: bool,
    /// Whether the tuning by ear plays: the sweep's part, the tonal balance, or both; below 32 kHz
    /// it rests, as the profile does. That it plays and nothing more, as of the hearing check: it
    /// says something of the user's hearing and taste.
    pub tuning_active: bool,
    /// What the delays add to what is heard: max − min delay after normalisation, ms.
    pub added_latency_ms: f32,
    /// Why a profile that is switched on does not run: `power_off`, `original_sound`,
    /// `low_rate`, `compare` or `refused`; `power_off` too when the hearing check or the tuning by
    /// ear is what the power rests, or another part is (Windows, where it ends the lane),
    /// `original_sound` when that keeps the tuning by ear from playing, and `low_rate` when the
    /// lane's rate does; `effect_outdated`
    /// when nothing of a saved calibration plays, or no tuning by ear beside no profile, because
    /// Windows still runs an older version of the APO mode's effect (known while sound plays:
    /// `null` once that effect has been silent for a few seconds); `null` otherwise.
    pub reason: Option<&'static str>,
    /// Whether microphone measurement is available for this device and microphone, and why not:
    /// the same pure availability policy the calibration wizard uses, reported for diagnostics.
    pub measurement: MeasurementStatus,
}

/// `output.calibration.measurement` in `--status --json`: whether a microphone measurement could
/// start now, and the closed `MeasureRefusal::code` when not.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeasurementStatus {
    pub available: bool,
    pub reason: Option<&'static str>,
}

impl MeasurementStatus {
    /// From the shared pure availability facts.
    #[must_use]
    pub fn of(facts: &crossfx_core::calibration::MeasureAvailability) -> Self {
        let refusal = crossfx_core::calibration::measure_availability(facts);
        Self {
            available: refusal.is_none(),
            reason: refusal
                .as_ref()
                .map(crossfx_core::calibration::MeasureRefusal::code),
        }
    }

    /// The value of the text status's `measurement:` line.
    #[must_use]
    pub fn line(&self) -> String {
        match self.reason {
            None => "available".to_owned(),
            Some(reason) => format!("unavailable ({reason})"),
        }
    }
}

impl CalibrationStatus {
    /// From what the engine reports it plays, the table the app gave it, the power, whether the
    /// original's sound is asked for, and the lane's rate.
    #[must_use]
    pub fn of(
        playing: crossfx_core::calibration::Playing,
        table: &[crossfx_core::calibration::OutputCalibration],
        power: bool,
        original: bool,
        rate: u32,
    ) -> Self {
        // A preview is unsaved: its entry is not in the table (`playing.entry` is None), so
        // entry-dependent fields stay consistent (saved false, no active parts with empty data)
        // instead of reporting timing/room active with no delays or cuts.
        let entry = playing
            .entry
            .and_then(|index| table.get(usize::from(index)));
        let preview = playing.preview;
        // The speakers, the delays and the room describe the desk, not an effect: the power rests
        // them only where it ends the lane that plays them.
        let lane_off = !power && POWER_ENDS_THE_LANE;
        let parts_heard = !original && !preview && !lane_off;
        let profile_playing = playing.profile && entry.is_some() && !preview;
        let spec = entry.and_then(|entry| entry.profile_spec().ok().flatten());
        let design = spec
            .and_then(|spec| crossfx_dsp::correction::design(&spec, f64::from(rate.max(1))).ok());
        // The rate is 0 until a pair is built, which says nothing of it.
        let low_rate = rate > 0 && f64::from(rate) < crossfx_dsp::correction::LOWEST_RUNNING_RATE;
        let reason = if !profile_playing {
            // The hearing check rests with the power on both systems, as the profile does.
            let desk = playing.speakers || playing.timing || playing.room || playing.response;
            let rests = !original
                && !preview
                && entry.is_some()
                && (((playing.hearing || playing.tuning) && !power) || (desk && lane_off));
            let tuned = playing.tuning && !preview && entry.is_some();
            if rests {
                Some("power_off")
            } else if tuned && original {
                Some("original_sound")
            } else {
                (tuned && low_rate).then_some("low_rate")
            }
        } else if original {
            Some("original_sound")
        } else if playing.compare {
            Some("compare")
        } else if !power {
            Some("power_off")
        } else if f64::from(rate) < crossfx_dsp::correction::LOWEST_RUNNING_RATE {
            Some("low_rate")
        } else if spec.is_some() && design.is_none() {
            Some("refused")
        } else {
            None
        };
        // Delays as the lane applies them: normalised by subtracting the earliest layout
        // position's delay; only positions actually delayed (> 0) are listed.
        let delays = if playing.timing && parts_heard {
            entry
                .map(|entry| normalised_delays(&entry.delays_ms, playing.layout))
                .unwrap_or_default()
        } else {
            std::collections::BTreeMap::new()
        };
        let timing_active = !delays.is_empty();
        let room_cuts = if playing.room && parts_heard {
            entry
                .and_then(|entry| entry.room_spec().ok().flatten())
                .map_or(0, |room| room.cuts().len())
        } else {
            0
        };
        Self {
            saved: playing.entry.is_some(),
            profile: profile_playing
                .then(|| entry.map(|entry| entry.profile.clone()).unwrap_or_default()),
            profile_active: profile_playing && reason.is_none(),
            preamp_db: design
                .filter(|_| profile_playing)
                .map(|design| (design.preamp_db * 10.0).round() / 10.0),
            speakers_active: playing.speakers && parts_heard && entry.is_some(),
            delays,
            timing_active,
            room_cuts,
            room_active: room_cuts > 0,
            // The power rests the person's part and not the speakers', as in the lane.
            hearing_active: playing.hearing && parts_heard && power && entry.is_some(),
            response_active: playing.response && parts_heard && entry.is_some(),
            tuning_active: playing.tuning && parts_heard && power && !low_rate && entry.is_some(),
            added_latency_ms: if timing_active {
                playing.added_latency_ms
            } else {
                0.0
            },
            reason,
            measurement: MeasurementStatus {
                available: true,
                reason: None,
            },
        }
    }

    /// Fill in the measurement availability from the shared pure policy (status/diagnostics).
    pub fn with_measurement(
        mut self,
        facts: &crossfx_core::calibration::MeasureAvailability,
    ) -> Self {
        self.measurement = MeasurementStatus::of(facts);
        if facts.effect_outdated && self.saved {
            // With the original's sound a newer effect would play no calibration either: a restart
            // of Windows is not the answer then.
            self.reason = Some(if facts.sound_mode_supported {
                "effect_outdated"
            } else {
                "original_sound"
            });
        }
        self
    }

    /// The effect in use plays everything but the tuning by ear, and the entry in force, of
    /// `table`, has one. A profile that plays keeps its own reason, which is none.
    #[must_use]
    pub fn with_tuning_outdated(
        mut self,
        outdated: bool,
        playing: crossfx_core::calibration::Playing,
        table: &[crossfx_core::calibration::OutputCalibration],
    ) -> Self {
        let tuned = || {
            (playing.entry)
                .and_then(|index| table.get(usize::from(index)))
                .is_some_and(|entry| entry.tuning_spec().is_some())
        };
        if outdated && self.reason.is_none() && self.profile.is_none() && tuned() {
            self.reason = Some("effect_outdated");
        }
        self
    }

    /// The `calibration:` line of the text status.
    #[must_use]
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(profile) = &self.profile {
            let name = if profile.is_empty() {
                "headphone profile"
            } else {
                profile
            };
            parts.push(match self.reason {
                None => name.to_owned(),
                Some(reason) => format!("{name} (resting: {reason})"),
            });
        }
        if self.speakers_active {
            parts.push("channels checked".to_owned());
        }
        if self.timing_active {
            parts.push(format!("delays +{:.2} ms", self.added_latency_ms));
        }
        if self.room_active {
            parts.push(format!("room {} cuts", self.room_cuts));
        }
        if self.hearing_active {
            parts.push("hearing check".to_owned());
        }
        if self.response_active {
            parts.push("full range corrected".to_owned());
        }
        if self.tuning_active {
            parts.push("tuned by ear".to_owned());
        }
        if parts.is_empty() {
            "none".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// The delays as the lane plays them for `layout`: each delay minus the earliest layout
/// position's delay, with positions at 0 left out. A missing layout checks every named position.
fn normalised_delays(
    delays: &std::collections::BTreeMap<String, f32>,
    layout: crossfx_core::calibration::Layout,
) -> std::collections::BTreeMap<String, f32> {
    use crossfx_core::calibration::Position;
    let positions: Vec<Position> = {
        let in_layout: Vec<Position> = layout.positions().iter().flatten().copied().collect();
        if in_layout.is_empty() {
            Position::ALL.to_vec()
        } else {
            in_layout
        }
    };
    let delay_of =
        |position: &Position| -> f32 { delays.get(position.name()).copied().unwrap_or(0.0) };
    let earliest = positions.iter().map(delay_of).fold(f32::INFINITY, f32::min);
    if !earliest.is_finite() {
        return std::collections::BTreeMap::new();
    }
    positions
        .iter()
        .filter_map(|position| {
            let normalised = delay_of(position) - earliest;
            (normalised > 0.0).then(|| (position.name().to_owned(), normalised))
        })
        .collect()
}

/// The input lane: a [`LaneStatus`] and the noise suppression in force.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InputLaneStatus {
    #[serde(flatten)]
    pub lane: LaneStatus,
    /// The Settings override: `preset`, `off`, `light`, `medium` or `strong`.
    pub noise_suppression: &'static str,
    /// The level the denoiser runs at once the override is applied.
    pub denoise_level: &'static str,
    /// Whether the microphone lane is hidden ([`App::microphone_hidden`]): by «Как в оригинальном
    /// FxSound LLC» = Everything, and where the microphone is not shown by default while Settings ▸
    /// Experimental ▸ "Microphone processing" is off (Windows in 1.0; neither platform since
    /// 1.1.0). A hidden lane is never enabled.
    pub hidden: bool,
    /// Whether the microphone is captured RAW, without Windows' own capture processing (Voice
    /// Clarity among it): `true` RAW, `false` with Windows' processing, as in 1.0, where the
    /// device does not support RAW or refused it; `null` while the lane has no stream, and on
    /// Linux (1.1).
    pub raw: Option<bool>,
}

/// The microphone's telemetry, as the readout strip shows it. Reductions are positive dB.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct InputMeters {
    /// The denoiser's opinion that the last frame was voice, `0..=1`.
    pub voice_probability: f64,
    /// The running noise floor, dBFS; `null` until there has been a measurement.
    pub noise_floor_db: Option<f64>,
    pub denoise_reduction_db: f64,
    pub gate_reduction_db: f64,
    pub compressor_reduction_db: f64,
    pub deesser_reduction_db: f64,
    /// Whether the denoiser is actually processing (on, not `off`, and at 48 kHz).
    pub denoise_running: bool,
    /// Whether the de-esser is actually processing (the source has a sibilance band).
    pub deesser_running: bool,
}

/// The document `--status` reports, read from the controller.
#[must_use]
pub fn status_document(app: &App) -> StatusDocument {
    let state = &app.state;
    let audio = app.audio_status();
    let edit = state.direction;
    let lane = |direction: DeviceDirection| {
        let device = state.device_for(direction);
        let preset = app.lane_preset(direction);
        LaneStatus {
            enabled: state.lane_enabled(direction),
            device: device.map(|d| d.description.clone()),
            node_name: device.map(|d| d.name.clone()),
            preset: preset.map(|(name, _)| name.to_owned()),
            modified: preset.is_some_and(|(_, modified)| modified),
            app_rule: (direction == DeviceDirection::Output)
                .then(|| {
                    app.app_rule_in_force().map(|key| AppRuleStatus {
                        app: key.display().to_owned(),
                        binary: key.binary.clone(),
                        preset: app.app_rule_preset().unwrap_or_default().to_owned(),
                        own_preset: app.user_own_output_preset().unwrap_or_default(),
                    })
                })
                .flatten(),
            active: match direction {
                DeviceDirection::Output => state.output_active,
                DeviceDirection::Input => state.input_active,
            },
            processed_secs: app.audio_status_for(direction).processed_secs,
            ring: LaneRingStatus::of(app.audio_status_for(direction)),
            calibration: (direction == DeviceDirection::Output).then(|| {
                let status = app.audio_status_for(direction);
                CalibrationStatus::of(
                    status.calibration,
                    &app.settings().output_calibrations,
                    state.power,
                    app.windows_parity().sound(),
                    status.sample_rate,
                )
                .with_measurement(&app.calibration_measurement_availability())
                .with_tuning_outdated(
                    app.apo_tuning_outdated(),
                    status.calibration,
                    &app.settings().output_calibrations,
                )
            }),
        }
    };
    let effect = |effect: Effect| Level(state.effect(effect));
    let presets = |lane: DeviceDirection| preset_lists(&app.lane_preset_list(lane));
    let output_device_list = device_list(app, DeviceDirection::Output);
    let input_device_list = device_list(app, DeviceDirection::Input);
    let parity = app.windows_parity();
    let palette = app.palette();

    StatusDocument {
        schema: STATUS_SCHEMA,
        version: env!("CARGO_PKG_VERSION"),
        power: state.power,
        audio: if !app.has_audio() {
            "unavailable"
        } else if app.sound_is_processed() {
            "processing"
        } else {
            "idle"
        },
        preset: state.preset_label_plain(),
        device: state.device().map(|d| d.description.clone()),
        edit_direction: edit.key(),
        view: match state.view {
            ViewMode::Pro => "pro",
            ViewMode::Lite => "lite",
        },
        theme: if palette.is_dark() { "dark" } else { "light" },
        theme_preset: palette.preset().key(),
        effects: EffectLevels {
            fidelity: effect(Effect::Fidelity),
            ambience: effect(Effect::Ambience),
            surround: effect(Effect::Surround),
            dynamic_boost: effect(Effect::DynamicBoost),
            bass: effect(Effect::Bass),
            clarity: effect(Effect::Fidelity),
            dynamicboost: effect(Effect::DynamicBoost),
        },
        master_gain_db: state.master_gain_db.round() as i64,
        balance_db: state.balance_db.round() as i64,
        volume_leveling: rounded(state.volume_leveling, 1),
        filter_q: rounded(state.filter_q, 1),
        eq: EqStatus {
            enabled: state.eq_on,
            bands: state.eq_bands.len(),
            max_bands: eq::MAX_BANDS,
        },
        format: FormatStatus {
            sample_rate: audio.sample_rate,
            channels: audio.channels,
        },
        ring: RingStatus {
            dropped_frames: audio.dropped_frames,
            underrun_frames: audio.underrun_frames,
            resyncs: audio.resyncs,
            format_mismatches: audio.format_mismatches,
        },
        output: lane(DeviceDirection::Output),
        input: InputLaneStatus {
            lane: lane(DeviceDirection::Input),
            noise_suppression: app.settings().noise_suppression.key(),
            denoise_level: state.denoise_level.key(),
            hidden: app.microphone_hidden(),
            raw: app.audio_status_for(DeviceDirection::Input).capture_raw,
        },
        input_meters: input_meters(state),
        echo_cancel: EchoCancelStatus::of(app),
        pc_sound_in_mic: PcSoundStatus::of(app),
        presets: preset_lists(&state.presets),
        selected_preset: state.preset().map(|p| p.name.clone()),
        output_presets: presets(DeviceDirection::Output),
        input_presets: presets(DeviceDirection::Input),
        output_devices: device_names(&output_device_list),
        input_devices: device_names(&input_device_list),
        output_device_list,
        input_device_list,
        selected_output: state
            .device_for(DeviceDirection::Output)
            .map(|d| d.description.clone()),
        selected_input: state
            .device_for(DeviceDirection::Input)
            .map(|d| d.description.clone()),
        equalizer: equalizer(state),
        apps: app_statuses_with_rule(app.app_rules(), app.app_streams(), app.app_rule_in_force()),
        windows_parity: parity.key(),
        apps_hidden: parity.changes(ParityClass::Full),
        speed_mode: SpeedModeStatus::of(app),
        audio_mode: app.audio_mode_status(),
        audio_input: app.audio_input_status(),
        apo: crossfx_core::PLATFORM
            .audio_modes
            .then(|| ApoStatus::of(app)),
        fxsound_driver: app
            .audio_mode()
            .filter(|_| crossfx_core::PLATFORM.audio_modes)
            .map(|resolution| FxsoundDriverStatus::of(&resolution.facts)),
        edition: app
            .audio_mode()
            .filter(|_| crossfx_core::PLATFORM.audio_modes)
            .map(|resolution| edition_key(resolution.facts.crossfx_driver.edition)),
        exclusive_hold: crossfx_core::PLATFORM.audio_modes.then(|| {
            let [output, input] = app.exclusive_hold();
            ExclusiveHoldStatus {
                output: output.map(crate::app::Hold::key),
                input: input.map(crate::app::Hold::key),
            }
        }),
        original_fxsound_running: crossfx_core::PLATFORM
            .audio_modes
            .then(|| app.original_fxsound_running()),
        real_output: app
            .real_output()
            .filter(|_| crossfx_core::PLATFORM.device_effects)
            .map(RealOutputStatus::of),
        device_effects: crossfx_core::PLATFORM
            .device_effects
            .then(|| DeviceEffectsStatus::of(app))
            .flatten(),
    }
}

/// The rule in force on the output lane (`output.app_rule`, item 3.6, design S §6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppRuleStatus {
    /// The application's name as the window shows it.
    pub app: String,
    /// Its program.
    pub binary: String,
    /// The preset its rule runs (even while a hand pick plays over it).
    pub preset: String,
    /// The user's own preset, back when the rule gives way.
    pub own_preset: String,
}

/// A preset list split into factory and user presets, each keeping the picker's order.
fn preset_lists(entries: &[crossfx_ui::state::PresetEntry]) -> PresetLists {
    let (built_in, user_defined): (Vec<_>, Vec<_>) =
        entries.iter().partition(|entry| entry.factory);
    let status = |entries: Vec<&crossfx_ui::state::PresetEntry>| {
        entries
            .into_iter()
            .map(|entry| PresetStatus {
                name: entry.name.clone(),
                modified: entry.modified,
            })
            .collect()
    };
    PresetLists {
        built_in: status(built_in),
        user_defined: status(user_defined),
    }
}

/// `direction`'s devices: the priority list's, most preferred first, present or not, then any
/// device present that the list has not learnt yet — the order the window's combo offers them in.
fn device_list(app: &App, direction: DeviceDirection) -> Vec<DeviceStatus> {
    let live = |name: &str| {
        app.state
            .devices
            .iter()
            .find(|d| d.direction == direction && d.name == name)
    };
    let mut list: Vec<DeviceStatus> = crate::priority::ranked(app.settings(), direction)
        .map(|config| {
            let device = live(&config.device_id);
            DeviceStatus {
                node_name: config.device_id.clone(),
                description: device
                    .map_or_else(|| config.device_name.clone(), |d| d.description.clone()),
                present: device.is_some(),
            }
        })
        .collect();
    for device in app
        .state
        .devices
        .iter()
        .filter(|d| d.direction == direction)
    {
        if !list.iter().any(|known| known.node_name == device.name) {
            list.push(DeviceStatus {
                node_name: device.name.clone(),
                description: device.description.clone(),
                present: true,
            });
        }
    }
    list
}

/// The original's `output_devices`: of `list`, the devices present, by the name the combo shows,
/// in its order.
fn device_names(list: &[DeviceStatus]) -> Vec<String> {
    list.iter()
        .filter(|device| device.present)
        .map(|device| device.description.clone())
        .collect()
}

/// The original's `equalizer` block, from the edit direction's controls. The bands' ranges are the
/// ones the window's wheels tune them over ([`crossfx_core::eq::band_frequency_range`]): the
/// original's ranges, with the first and last band reaching half a band past the ladder (0.4.0
/// audit R6).
fn equalizer(state: &UiState) -> Equalizer {
    let count = state.eq_bands.len();
    Equalizer {
        num_bands: count,
        master_gain: Level(state.master_gain_db),
        volume_leveling: exact(state.volume_leveling),
        filter_q: exact(state.filter_q),
        balance: Level(state.balance_db),
        bands: state
            .eq_bands
            .iter()
            .enumerate()
            .map(|(index, band)| {
                let (low, high) = crossfx_core::eq::band_frequency_range(index, count);
                BandStatus {
                    index,
                    frequency: exact(band.center_hz),
                    gain: exact(band.boost_db),
                    min_frequency: exact(low),
                    max_frequency: exact(high),
                }
            })
            .collect(),
    }
}

/// The microphone's telemetry as `--status` and the `input_meters` event report it.
#[must_use]
pub fn input_meters(state: &UiState) -> InputMeters {
    InputMeters {
        voice_probability: rounded(state.voice_probability, 2),
        // Read as the strip reads it: a floor is a measurement only while the microphone is
        // delivering and once the running minimum has come down from full scale — `0.0` is
        // `Meters::default()`, and a room at 0 dBFS is not a reading anyone will get.
        noise_floor_db: (state.input_active
            && state.noise_floor_db.is_finite()
            && state.noise_floor_db < 0.0)
            .then(|| rounded(state.noise_floor_db, 1)),
        denoise_reduction_db: rounded(state.denoise_reduction_db, 1),
        gate_reduction_db: rounded(state.gate_reduction_db, 1),
        compressor_reduction_db: rounded(state.compressor_reduction_db, 1),
        deesser_reduction_db: rounded(state.deesser_reduction_db, 1),
        denoise_running: state.denoise_running,
        deesser_running: state.deesser_running,
    }
}

/// `value` to `places` decimals, as an `f64` that prints as short as it reads: an `f32` widened
/// first would print `0.9300000071525574`.
pub(crate) fn rounded(value: f32, places: i32) -> f64 {
    let scale = 10_f64.powi(places);
    let value = (f64::from(value) * scale).round() / scale;
    if value.is_finite() { value } else { 0.0 }
}

/// What `--status` prints.
///
/// Plain `key: value` lines so it can be grepped from a shell script or a compositor rule, which
/// is the only reason anyone runs it: the version and the power, the edit direction's lane and
/// preset, a line per lane for the device and the preset, `direction` (the edit direction), the
/// controls, the format and the ring, and the microphone's telemetry as `input_*`. While the
/// microphone is hidden there is no line for its device or its preset.
pub(crate) fn status_report(app: &App) -> String {
    status_report_of(app, &status_document(app))
}

/// [`status_report`] of `doc`.
fn status_report_of(app: &App, doc: &StatusDocument) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let on_off = |on: bool| if on { "on" } else { "off" };
    let running = |on: bool| if on { "running" } else { "stopped" };
    let or_none = |value: &Option<String>| value.clone().unwrap_or_else(|| "(none)".to_owned());
    let preset = |lane: &LaneStatus| match &lane.preset {
        Some(name) if lane.modified => format!("{name}*"),
        Some(name) => name.clone(),
        None => "(none)".to_owned(),
    };

    let _ = writeln!(out, "version: {}", doc.version);
    let _ = writeln!(out, "power: {}", on_off(doc.power));
    let _ = writeln!(out, "audio: {}", doc.audio);
    let _ = writeln!(out, "preset: {}", doc.preset);
    // `output:` is the output lane's device whichever lane the window shows; the microphone has
    // `input:` beside it.
    let _ = writeln!(out, "output: {}", or_none(&doc.output.device));
    let microphone = !doc.input.hidden;
    if microphone {
        let _ = writeln!(out, "input: {}", or_none(&doc.input.lane.device));
    }
    let _ = writeln!(out, "output_preset: {}", preset(&doc.output));
    if let Some(rule) = &doc.output.app_rule {
        let _ = writeln!(
            out,
            "app rule: {}, for {} (own preset: {})",
            rule.preset, rule.app, rule.own_preset
        );
    }
    if let Some(calibration) = &doc.output.calibration {
        let _ = writeln!(out, "calibration: {}", calibration.line());
        let _ = writeln!(out, "measurement: {}", calibration.measurement.line());
    }
    if microphone {
        let _ = writeln!(out, "input_preset: {}", preset(&doc.input.lane));
    }
    let _ = writeln!(out, "direction: {}", doc.edit_direction);
    let _ = writeln!(out, "view: {}", doc.view);
    let _ = writeln!(out, "theme: {}", doc.theme);
    let _ = writeln!(out, "theme_preset: {}", doc.theme_preset);
    let _ = writeln!(out, "windows_parity: {}", doc.windows_parity);
    // The sound mode (Windows, item 3.5): the entry CrossFX runs and the choice, the APO's state
    // word (rev 4 R4-D42). Linux has neither.
    if let Some(apo) = &doc.apo {
        let mode = doc.audio_mode.as_ref().map_or_else(
            || format!("unknown ({})", app.settings().audio_mode.key()),
            AudioModeStatus::line,
        );
        let _ = writeln!(out, "audio_mode: {mode}");
        if let Some(input) = &doc.audio_input {
            let _ = writeln!(out, "audio_input: {}", input.line());
        }
        let _ = writeln!(out, "apo: {}", apo.state());
        if let Some(microphone) = apo
            .details
            .as_ref()
            .and_then(|details| details.microphone.as_ref())
        {
            let mut line = format!("path={}", microphone.path);
            if let Some(state) = &microphone.state {
                line.push_str(&format!(" state={state}"));
            }
            if let Some(echo) = &microphone.echo {
                line.push_str(&format!(" echo={echo}"));
            }
            if let Some(cap_held) = microphone.cap_held {
                line.push_str(&format!(" cap_held={cap_held}"));
            }
            line.push_str(&format!(" fresh={}", microphone.fresh));
            let _ = writeln!(out, "microphone: {line}");
        }
        // The FxSound driver and what stands in the lanes' way (the driver design §4.10).
        let driver = doc
            .fxsound_driver
            .as_ref()
            .map_or_else(|| "unknown".to_owned(), FxsoundDriverStatus::line);
        let _ = writeln!(out, "fxsound_driver: {driver}");
        if let Some(hold) = doc.exclusive_hold {
            for (lane, held) in [("output", hold.output), ("input", hold.input)] {
                if let Some(held) = held {
                    let _ = writeln!(out, "exclusive_hold: {lane} {held}");
                }
            }
        }
    }
    // "No sound", and an effect of Windows that works twice.
    if let Some(silent) = doc
        .real_output
        .as_ref()
        .and_then(RealOutputStatus::silent_line)
    {
        let _ = writeln!(out, "real_output: {silent}");
    }
    for finding in app.device_effect_findings() {
        if finding.id.is_notice() && doc.device_effects.is_some() {
            let _ = writeln!(
                out,
                "device_effects: {} {}",
                finding.id.key(),
                finding.label
            );
        }
    }

    let effects = doc.effects;
    for (key, value) in [
        (Effect::Fidelity.key(), effects.fidelity),
        (Effect::Ambience.key(), effects.ambience),
        (Effect::Surround.key(), effects.surround),
        (Effect::DynamicBoost.key(), effects.dynamic_boost),
        (Effect::Bass.key(), effects.bass),
    ] {
        let _ = writeln!(out, "{key}: {value}");
    }

    let _ = writeln!(out, "master_gain: {} dB", doc.master_gain_db);
    let _ = writeln!(out, "balance: {} dB", doc.balance_db);
    let _ = writeln!(out, "volume_leveling: {:.1}", doc.volume_leveling);
    let _ = writeln!(out, "filter_q: {:.1}", doc.filter_q);
    let _ = writeln!(
        out,
        "eq: {} ({} bands, max {})",
        on_off(doc.eq.enabled),
        doc.eq.bands,
        doc.eq.max_bands
    );

    // How the ring between the two audio nodes is coping. Collected since CrossFX began and
    // published nowhere until 0.3.0, so nothing could assert on it and nobody whose audio
    // crackled could say how often. All four are cumulative since the stream was built.
    let _ = writeln!(out, "sample_rate: {} Hz", doc.format.sample_rate);
    let _ = writeln!(out, "channels: {}", doc.format.channels);
    let _ = writeln!(
        out,
        "ring: {} dropped, {} underrun, {} resyncs, {} format mismatches",
        doc.ring.dropped_frames,
        doc.ring.underrun_frames,
        doc.ring.resyncs,
        doc.ring.format_mismatches
    );
    // Each lane's own, whichever the edit direction is, with what the Windows lanes' two clocks
    // add (1.1): the device found empty, the jumps, the rate correction and the fill.
    for (key, lane) in [
        ("output_ring", &doc.output),
        ("input_ring", &doc.input.lane),
    ] {
        let ring = &lane.ring;
        let _ = writeln!(
            out,
            "{key}: {} dropped, {} underrun, {} resyncs, {} starved, {} jumps, {:+.1} ppm, fill \
             {} of {} frames, {} s processed",
            ring.dropped_frames,
            ring.underrun_frames,
            ring.resyncs,
            ring.device_starved,
            ring.overflow_jumps,
            ring.drift_ppm,
            ring.fill_frames,
            ring.target_frames,
            lane.processed_secs
        );
    }

    // The microphone: what it is set to, and what the strip under the window reads.
    let _ = writeln!(out, "noise_suppression: {}", doc.input.noise_suppression);
    let meters = doc.input_meters;
    let _ = writeln!(
        out,
        "input_denoise: {}, {}",
        doc.input.denoise_level,
        running(meters.denoise_running)
    );
    let _ = writeln!(
        out,
        "input_voice_probability: {:.2}",
        meters.voice_probability
    );
    let _ = writeln!(
        out,
        "input_noise_floor: {}",
        meters
            .noise_floor_db
            .map_or_else(|| "(none)".to_owned(), |db| format!("{db:.1} dB"))
    );
    let _ = writeln!(
        out,
        "input_denoise_reduction: {:.1} dB",
        meters.denoise_reduction_db
    );
    let _ = writeln!(
        out,
        "input_gate_reduction: {:.1} dB",
        meters.gate_reduction_db
    );
    let _ = writeln!(
        out,
        "input_compressor_reduction: {:.1} dB",
        meters.compressor_reduction_db
    );
    let _ = writeln!(
        out,
        "input_deesser_reduction: {:.1} dB, {}",
        meters.deesser_reduction_db,
        running(meters.deesser_running)
    );
    // How the microphone is captured (1.1): RAW, without Windows' own processing, or with it.
    let _ = writeln!(out, "input_raw: {}", doc.input.raw.map_or("(none)", on_off));
    let _ = writeln!(
        out,
        "echo_cancel: {}, {}{}",
        on_off(doc.echo_cancel.on),
        running(doc.echo_cancel.running),
        doc.echo_cancel.line_tail()
    );
    if doc.pc_sound_in_mic.on
        || doc.pc_sound_in_mic.running
        || !doc.pc_sound_in_mic.detail.is_empty()
    {
        let detail = if doc.pc_sound_in_mic.detail.is_empty() {
            String::new()
        } else {
            format!(" ({})", doc.pc_sound_in_mic.detail)
        };
        let _ = writeln!(
            out,
            "pc_sound_in_mic: {}, {}{detail}",
            on_off(doc.pc_sound_in_mic.on),
            running(doc.pc_sound_in_mic.running),
        );
    }
    // The speed modes (item 3.10), only when there is something to say.
    if let Some(line) = doc.speed_mode.line() {
        let _ = writeln!(out, "{line}");
    }

    out.trim_end().to_owned()
}

/// The same state as one JSON object, for anything that would otherwise parse the lines above.
///
/// The lines are the default, the form a shell script greps. Serialised with `serde_json`: the
/// nested lane objects carry a device description and a preset name, neither of which is under
/// this program's control.
#[must_use]
pub fn status_json(app: &App) -> String {
    serde_json::to_string(&status_document(app)).unwrap_or_else(|err| {
        // Only a map with non-string keys can fail to serialise, and this document has none.
        log::error!("could not serialise the status document: {err}");
        "{}".to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{InputCommand, OutputCommand};
    use clap::Parser as _;
    use crossfx_core::test_support::ScratchDir;
    use crossfx_core::{AudioDevice, DenoiseLevel, NoiseSuppressionOverride};
    use serde_json::Value;

    fn app() -> App {
        App::headless_for_tests()
    }

    /// A headless app from [`app_with_presets`], and the scratch directory its presets are in,
    /// which goes with it — also when the test panics. It stands in for the app everywhere.
    struct WithPresets {
        app: App,
        root: ScratchDir,
    }

    impl WithPresets {
        /// The directory the app keeps its user presets in: the speakers' `.fac` files directly,
        /// the microphone's voice presets under `Input/`.
        fn user_dir(&self) -> std::path::PathBuf {
            self.root.join("user")
        }
    }

    impl std::ops::Deref for WithPresets {
        type Target = App;

        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl std::ops::DerefMut for WithPresets {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    /// A headless app with two `.fac` presets for the speakers and two voice presets for the
    /// microphone, in a scratch directory of the test's own — `tag` names it — that goes with it.
    fn app_with_presets(tag: &str) -> WithPresets {
        let root = ScratchDir::new(&format!("commands-{tag}"));
        let factory = root.join("factory");
        std::fs::create_dir_all(&factory).expect("create the preset directory");
        for name in ["Alpha", "Beta"] {
            let preset = crossfx_core::Preset {
                name: name.to_owned(),
                ..crossfx_core::Preset::default()
            };
            crossfx_preset::save(&preset, &factory.join(format!("{name}.fac"))).expect("write");
        }
        let voice = |name: &str| crossfx_preset::input::InputPreset {
            name: name.to_owned(),
            ..crossfx_preset::input::InputPreset::default()
        };
        let mut a = app();
        a.use_presets_for_tests(
            vec![factory],
            root.join("user"),
            vec![voice("Clean Voice"), voice("Flat Voice")],
        );
        WithPresets { app: a, root }
    }

    #[test]
    fn a_shortcut_runs_the_commands_of_its_own_option() {
        use crossfx_core::HotkeyCommand;
        let mut app = app();
        let power = app.state.power;
        assert!(!run_hotkey(&mut app, HotkeyCommand::OnOff).failed);
        assert_ne!(app.state.power, power);
        assert_eq!(
            run_hotkey(&mut app, HotkeyCommand::OpenClose).window,
            WindowRequest {
                toggle: true,
                ..WindowRequest::default()
            }
        );
        for command in HotkeyCommand::ALL {
            let cli = crate::cli::Cli::try_parse_from(command.command_line().split(' '))
                .expect("an option of the program's");
            assert_eq!(cli.commands().len(), 1, "{command:?}");
            assert!(!cli.raises_like_windows(), "{command:?}");
        }
    }

    #[test]
    fn power_on_and_off_are_idempotent() {
        let mut a = app();
        run(&mut a, &[Command::Power(PowerCommand::On)]);
        assert!(a.state.power);
        run(&mut a, &[Command::Power(PowerCommand::On)]);
        assert!(
            a.state.power,
            "a second --power=on must not toggle it back off"
        );

        run(&mut a, &[Command::Power(PowerCommand::Off)]);
        assert!(!a.state.power);
        run(&mut a, &[Command::Power(PowerCommand::Toggle)]);
        assert!(a.state.power);
    }

    #[test]
    fn effects_arrive_on_the_gui_scale_and_reach_the_dsp_snapshot() {
        let mut a = app();
        run(
            &mut a,
            &[Command::Effects(vec![
                (Effect::Bass, 10.0),
                (Effect::Fidelity, 5.0),
            ])],
        );
        assert_eq!(a.state.effect(Effect::Bass), 10.0);
        assert!((a.params().effect(Effect::Bass) - 1.0).abs() < 1e-6);
        assert!((a.params().effect(Effect::Fidelity) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_band_list_naming_a_band_the_equalizer_lacks_is_refused_whole_with_the_bands_named() {
        // 0.4.0 audit #51: `--set_band_gain=3:4,12:2` on ten bands changed nothing and said
        // nothing.
        let mut a = app();
        assert_eq!(a.state.eq_bands.len(), 10);
        let outcome = run(
            &mut a,
            &[Command::BandGains(vec![(3, 4.0), (12, 2.0), (30, 6.0)])],
        );
        assert!(outcome.failed, "a script has to be able to tell");
        assert!(
            outcome.stderr.contains("--set_band_gain")
                && outcome.stderr.contains("no bands 12, 30")
                && outcome.stderr.contains("0 to 9"),
            "{}",
            outcome.stderr
        );
        assert!(
            a.state.eq_bands.iter().all(|b| b.boost_db == 0.0),
            "nothing on the list is set, band 3 included"
        );
        let centre = a.state.eq_bands[0].center_hz;
        let outcome = run(
            &mut a,
            &[Command::BandFrequencies(vec![(0, 50.0), (10, 900.0)])],
        );
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("--set_band_freq") && outcome.stderr.contains("no band 10"),
            "{}",
            outcome.stderr
        );
        assert_eq!(a.state.eq_bands[0].center_hz, centre);
        // A list the equalizer has every band of goes through, and says nothing.
        let outcome = run(&mut a, &[Command::BandGains(vec![(3, 4.0), (9, -2.0)])]);
        assert!(
            !outcome.failed && outcome.stderr.is_empty(),
            "{}",
            outcome.stderr
        );
        assert_eq!(a.state.eq_bands[3].boost_db, 4.0);
        assert_eq!(a.state.eq_bands[9].boost_db, -2.0);

        // The same list applies once the layout is big enough, and --num_bands comes first.
        run(
            &mut a,
            &[
                Command::NumBands(31),
                Command::BandGains(vec![(0, 6.0), (30, 6.0)]),
            ],
        );
        assert_eq!(a.state.eq_bands.len(), 31);
        assert_eq!(a.state.eq_bands[0].boost_db, 6.0);
        assert_eq!(a.state.eq_bands[30].boost_db, 6.0);
    }

    #[test]
    fn a_band_frequency_outside_the_bands_range_is_refused_whole_with_the_range_named() {
        // The manual page said the running instance enforces each band's range; it took any
        // 20-20000 Hz for any band, so band 0 of ten could be sent to 10 kHz, past all the others.
        let mut a = app();
        assert_eq!(a.state.eq_bands.len(), 10);
        assert_eq!(crossfx_core::eq::band_frequency_range(0, 10), (46.0, 85.0));
        let centres: Vec<f32> = a.state.eq_bands.iter().map(|b| b.center_hz).collect();
        let outcome = run(
            &mut a,
            &[Command::BandFrequencies(vec![(1, 150.0), (0, 10_000.0)])],
        );
        assert!(outcome.failed, "a script has to be able to tell");
        assert!(
            outcome.stderr.contains("--set_band_freq")
                && outcome
                    .stderr
                    .contains("band 0 is tuned from 46 to 85 Hz, not 10000 Hz"),
            "{}",
            outcome.stderr
        );
        assert!(!outcome.stderr.contains("band 1"), "{}", outcome.stderr);
        let after: Vec<f32> = a.state.eq_bands.iter().map(|b| b.center_hz).collect();
        assert_eq!(
            after, centres,
            "nothing on the list is set, band 1 included"
        );

        // Each end of a range is in it, and a list inside the ranges goes through, saying nothing.
        let outcome = run(
            &mut a,
            &[Command::BandFrequencies(vec![(0, 46.0), (9, 20_000.0)])],
        );
        assert!(
            !outcome.failed && outcome.stderr.is_empty(),
            "{}",
            outcome.stderr
        );
        assert_eq!(a.state.eq_bands[0].center_hz, 46.0);
        assert_eq!(a.state.eq_bands[9].center_hz, 20_000.0);
    }

    #[test]
    fn a_forget_device_waits_for_the_first_device_list_only_where_one_will_come() {
        // No engine: no list will come, and the line is refused at once.
        assert!(!waits_for_the_device_list(
            &app(),
            &[Command::ForgetDevice("Old Dock".to_owned())]
        ));
        let dir = tempfile::tempdir().expect("scratch directory");
        let engine = crate::audio_link::FakeEngine::new();
        let mut a = App::start_for_tests(
            crossfx_core::Settings::default(),
            crossfx_preset::PresetStore::with_dirs(Vec::new(), dir.path().join("presets")),
            crossfx_preset::InputPresetStore::with_dirs(Vec::new(), dir.path().join("input")),
            &engine,
        );
        let forget = [
            Command::Power(PowerCommand::On),
            Command::ForgetDevice("Old Dock".to_owned()),
        ];
        assert!(
            waits_for_the_device_list(&a, &forget),
            "the whole line waits"
        );
        assert!(
            !waits_for_the_device_list(&a, &[Command::Power(PowerCommand::On)]),
            "a line without it does not"
        );
        engine.feed(crossfx_core::messages::AudioToUi::Devices(Vec::new()));
        a.poll_audio();
        assert!(!waits_for_the_device_list(&a, &forget), "the list is in");
    }

    #[test]
    fn a_next_output_or_next_input_waits_for_the_first_device_list_and_then_steps() {
        // 0.4.0: a D-Bus `NextOutput` that started CrossFX through the bus reached an instance
        // with no list to step through, went nowhere, and still succeeded.
        let next_output = [Command::Output(OutputCommand::Next)];
        let next_input = [Command::Input(InputCommand::Next)];
        assert!(
            !waits_for_the_device_list(&app(), &next_output),
            "no engine, no list to wait for"
        );
        let dir = tempfile::tempdir().expect("scratch directory");
        let engine = crate::audio_link::FakeEngine::new();
        let mut a = App::start_for_tests(
            crossfx_core::Settings::default(),
            crossfx_preset::PresetStore::with_dirs(Vec::new(), dir.path().join("presets")),
            crossfx_preset::InputPresetStore::with_dirs(Vec::new(), dir.path().join("input")),
            &engine,
        );
        assert!(waits_for_the_device_list(&a, &next_output));
        assert!(waits_for_the_device_list(&a, &next_input));
        assert!(
            !waits_for_the_device_list(&a, &[Command::Output(OutputCommand::Detach)]),
            "a line that names no step does not wait"
        );

        engine.feed(crossfx_core::messages::AudioToUi::Devices(mixed_devices()));
        a.poll_audio();
        assert!(
            !waits_for_the_device_list(&a, &next_output),
            "the list is in"
        );
        for (line, lane) in [
            (&next_output, crossfx_core::DeviceDirection::Output),
            (&next_input, crossfx_core::DeviceDirection::Input),
        ] {
            let before = a.state.selection(lane);
            let outcome = run(&mut a, line);
            assert!(!outcome.failed, "{:?}", outcome.stderr);
            let after = a.state.selection(lane);
            assert!(
                after.is_some() && after != before,
                "{lane:?}: {before:?} → {after:?}"
            );
            assert_eq!(a.state.devices[after.unwrap()].direction, lane);
        }
    }

    #[test]
    fn forget_device_fails_the_line_with_the_reason_when_it_forgets_nothing() {
        // Before the first device list nothing is known to be unplugged (0.4.0 audit #34).
        let mut a = app();
        let outcome = run(&mut a, &[Command::ForgetDevice("Old Dock".to_owned())]);
        assert!(outcome.failed);
        assert!(
            outcome
                .stderr
                .contains("has not listed the audio devices yet"),
            "{}",
            outcome.stderr
        );
    }

    #[test]
    fn window_commands_come_back_as_a_request_rather_than_acting() {
        let mut a = app();
        let outcome = run(&mut a, &[Command::Window(WindowCommand::Toggle)]);
        assert!(outcome.window.toggle);
        assert!(!outcome.window.quit);

        let outcome = run(&mut a, &[Command::Quit]);
        assert!(outcome.window.quit);
    }

    #[test]
    fn status_reports_how_the_ring_is_coping() {
        // Four counters that were collected correctly since CrossFX began and then thrown away:
        // they crossed no process boundary and appeared in no message, so nothing could assert on
        // them and nobody whose audio crackled could say how often.
        let mut a = app();
        let outcome = run(&mut a, &[Command::Status { json: false }]);
        assert!(
            outcome
                .stdout
                .contains("ring: 0 dropped, 0 underrun, 0 resyncs, 0 format mismatches"),
            "{}",
            outcome.stdout
        );
        assert!(outcome.stdout.contains("sample_rate: 48000 Hz"));
        assert!(outcome.stdout.contains("channels: 2"));
    }

    /// `--status --json`, parsed.
    fn status(a: &mut App) -> Value {
        let outcome = run(a, &[Command::Status { json: true }]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        serde_json::from_str(&outcome.stdout)
            .unwrap_or_else(|err| panic!("--status --json is not JSON ({err}): {}", outcome.stdout))
    }

    /// `--status`, as `key` → `value` for every line.
    fn status_lines(a: &mut App) -> Vec<(String, String)> {
        let outcome = run(a, &[Command::Status { json: false }]);
        outcome
            .stdout
            .lines()
            .map(|line| {
                let (key, value) = line
                    .split_once(": ")
                    .unwrap_or_else(|| panic!("not a `key: value` line: {line:?}"));
                (key.to_owned(), value.to_owned())
            })
            .collect()
    }

    fn line<'a>(lines: &'a [(String, String)], key: &str) -> &'a str {
        lines
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or_else(|| panic!("no `{key}:` line in {lines:?}"))
    }

    #[test]
    fn status_can_come_back_as_json_and_the_lines_are_the_default() {
        // JSON is opt-in: the lines are the form a shell script greps.
        let mut a = app();
        let lines = run(&mut a, &[Command::Status { json: false }]);
        assert!(lines.stdout.starts_with("version: "), "{}", lines.stdout);
        assert!(!lines.stdout.trim_start().starts_with('{'));

        let json = status(&mut a);
        assert!(json.is_object(), "{json}");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    /// Every key of schema 1, nested ones by their path (`[]` for an element of an array), for a
    /// window with presets and devices. The applications' own keys are checked where the
    /// applications are (`dbus.rs` and this file's `apps` tests).
    const SCHEMA_ONE_KEYS: &[&str] = &[
        "apps",
        "apps_hidden",
        "audio",
        "balance_db",
        "device",
        "echo_cancel",
        "echo_cancel.on",
        "echo_cancel.running",
        "edit_direction",
        "effects",
        "effects.ambience",
        "effects.bass",
        "effects.clarity",
        "effects.dynamic_boost",
        "effects.dynamicboost",
        "effects.fidelity",
        "effects.surround",
        "eq",
        "eq.bands",
        "eq.enabled",
        "eq.max_bands",
        "equalizer",
        "equalizer.balance",
        "equalizer.bands",
        "equalizer.bands[].frequency",
        "equalizer.bands[].gain",
        "equalizer.bands[].index",
        "equalizer.bands[].max_frequency",
        "equalizer.bands[].min_frequency",
        "equalizer.filter_q",
        "equalizer.master_gain",
        "equalizer.num_bands",
        "equalizer.volume_leveling",
        "filter_q",
        "format",
        "format.channels",
        "format.sample_rate",
        "input",
        "input.active",
        "input.denoise_level",
        "input.device",
        "input.enabled",
        "input.hidden",
        "input.modified",
        "input.node_name",
        "input.noise_suppression",
        "input.preset",
        "input_device_list",
        "input_device_list[].description",
        "input_device_list[].node_name",
        "input_device_list[].present",
        "input_devices",
        "input_meters",
        "input_meters.compressor_reduction_db",
        "input_meters.deesser_reduction_db",
        "input_meters.deesser_running",
        "input_meters.denoise_reduction_db",
        "input_meters.denoise_running",
        "input_meters.gate_reduction_db",
        "input_meters.noise_floor_db",
        "input_meters.voice_probability",
        "input_presets",
        "input_presets.built_in",
        "input_presets.built_in[].modified",
        "input_presets.built_in[].name",
        "input_presets.user_defined",
        "master_gain_db",
        "output",
        "output.active",
        "output.device",
        "output.enabled",
        "output.modified",
        "output.node_name",
        "output.preset",
        "output_device_list",
        "output_device_list[].description",
        "output_device_list[].node_name",
        "output_device_list[].present",
        "output_devices",
        "output_presets",
        "output_presets.built_in",
        "output_presets.built_in[].modified",
        "output_presets.built_in[].name",
        "output_presets.user_defined",
        "power",
        "preset",
        "presets",
        "presets.built_in",
        "presets.built_in[].modified",
        "presets.built_in[].name",
        "presets.user_defined",
        "ring",
        "ring.dropped_frames",
        "ring.format_mismatches",
        "ring.resyncs",
        "ring.underrun_frames",
        "schema",
        "selected_input",
        "selected_output",
        "selected_preset",
        "theme",
        "theme_preset",
        "version",
        "view",
        "volume_leveling",
        "windows_parity",
    ];

    /// Every key in `value`, by its path.
    fn key_paths(value: &Value, path: &str, out: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    key_paths(value, &path, out);
                    out.insert(path);
                }
            }
            Value::Array(items) => {
                for item in items {
                    key_paths(item, &format!("{path}[]"), out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn every_key_schema_one_prints_is_still_printed_while_the_schema_is_one() {
        // The compatibility rule (the man page's STATUS DOCUMENT): `schema` is a compatibility
        // number. Keys are only added, which leaves it alone; a key removed or renamed raises it,
        // and this list goes with the old number.
        let mut a = app_with_presets("schema-one");
        a.receive(crossfx_core::messages::AudioToUi::Devices(mixed_devices()));
        let json = status(&mut a);
        assert_eq!(
            STATUS_SCHEMA, 1,
            "a new number takes a new list of what it keeps"
        );
        let mut printed = std::collections::BTreeSet::new();
        key_paths(&json, "", &mut printed);
        let gone: Vec<&&str> = SCHEMA_ONE_KEYS
            .iter()
            .filter(|key| !printed.contains(**key))
            .collect();
        assert!(
            gone.is_empty(),
            "schema 1 printed these and this document does not: {gone:?}"
        );
    }

    #[test]
    fn the_controls_and_the_audio_have_the_json_kinds_the_manual_gives_them() {
        // A key's JSON kind belongs to the schema as much as its name (the man page's
        // Compatibility), and a strictly typed reader — Go's `encoding/json` into an `int` —
        // rejects `-6.0` where it decodes an integer: `master_gain_db`, `balance_db` and a whole
        // effect level are integers.
        let mut a = app();
        run(
            &mut a,
            &[
                Command::MasterGain(-6.0),
                Command::Balance(3.0),
                Command::Effects(vec![(Effect::Bass, 7.0)]),
            ],
        );
        let json = status(&mut a);
        assert_eq!(json["power"], true);
        assert_eq!(json["audio"], "unavailable");
        assert_eq!(json["edit_direction"], "output");
        assert_eq!(json["view"], "pro");
        assert_eq!(json["theme"], "dark");
        assert!(json["device"].is_null());
        assert_eq!(json["master_gain_db"].as_i64(), Some(-6));
        assert_eq!(json["balance_db"].as_i64(), Some(3));
        assert!(json["volume_leveling"].is_f64());
        assert!(json["filter_q"].is_f64());
        for effect in Effect::ALL {
            assert!(
                json["effects"][effect.key()].is_i64(),
                "effects.{} should be a whole number: {json}",
                effect.key()
            );
        }
        assert_eq!(json["effects"]["bass"].as_i64(), Some(7));
        assert_eq!(json["eq"]["enabled"], true);
        assert_eq!(json["eq"]["bands"].as_u64(), Some(10));
        assert_eq!(json["eq"]["max_bands"].as_u64(), Some(eq::MAX_BANDS as u64));
        assert_eq!(json["format"]["sample_rate"].as_u64(), Some(48_000));
        assert_eq!(json["format"]["channels"].as_u64(), Some(2));
        for key in [
            "dropped_frames",
            "underrun_frames",
            "resyncs",
            "format_mismatches",
        ] {
            assert_eq!(json["ring"][key].as_u64(), Some(0), "ring.{key}: {json}");
        }
    }

    #[test]
    fn each_lane_reports_its_own_ring_and_what_it_processed() {
        // The microphone's lane says how its ring is doing; the window edits the output lane.
        let mut a = app();
        a.receive(crossfx_core::messages::AudioToUi::Status {
            direction: DeviceDirection::Input,
            status: crossfx_core::AudioStatus {
                processed_secs: 42,
                dropped_frames: 7000,
                underrun_frames: 960,
                resyncs: 2,
                device_starved: 3,
                overflow_jumps: 1,
                drift_ppm: -37.25,
                ring_fill_frames: 1270,
                ring_target_frames: 1264,
                ..crossfx_core::AudioStatus::default()
            },
        });
        let json = status(&mut a);
        let input = &json["input"]["ring"];
        for (key, value) in [
            ("dropped_frames", 7000),
            ("underrun_frames", 960),
            ("resyncs", 2),
            ("format_mismatches", 0),
            ("device_starved", 3),
            ("overflow_jumps", 1),
            ("fill_frames", 1270),
            ("target_frames", 1264),
        ] {
            assert_eq!(input[key].as_u64(), Some(value), "input.ring.{key}: {json}");
            assert_eq!(
                json["output"]["ring"][key].as_u64(),
                Some(0),
                "output.ring.{key}: the other lane's own"
            );
        }
        assert_eq!(input["drift_ppm"].as_f64(), Some(-37.3), "to one decimal");
        assert!(json["output"]["ring"]["drift_ppm"].is_f64(), "{json}");
        assert_eq!(json["input"]["processed_secs"].as_u64(), Some(42));
        assert_eq!(json["output"]["processed_secs"].as_u64(), Some(0));
        // The document's own `ring` stays the edit direction's, as in 1.0.
        assert_eq!(json["ring"]["underrun_frames"].as_u64(), Some(0));
        assert_eq!(json["ring"].as_object().map(serde_json::Map::len), Some(4));
        // And the text: a line per lane beside the edit direction's `ring:`.
        let lines = status_lines(&mut a);
        assert_eq!(
            line(&lines, "input_ring"),
            "7000 dropped, 960 underrun, 2 resyncs, 3 starved, 1 jumps, -37.3 ppm, fill 1270 of \
             1264 frames, 42 s processed"
        );
        assert_eq!(
            line(&lines, "output_ring"),
            "0 dropped, 0 underrun, 0 resyncs, 0 starved, 0 jumps, +0.0 ppm, fill 0 of 0 frames, \
             0 s processed"
        );
        assert_eq!(
            line(&lines, "ring"),
            "0 dropped, 0 underrun, 0 resyncs, 0 format mismatches"
        );
    }

    /// What `fxmcp`'s `status.go` decodes (the original's
    /// `fxmcp/internal/fxsound/status.go:18-72`), by JSON kind: every key
    /// `FxController::printStatus` writes.
    fn assert_upstream_shape(json: &Value) {
        assert!(json["version"].is_string(), "version: {json}");
        assert!(json["power"].is_boolean(), "power: {json}");
        for list in ["built_in", "user_defined"] {
            for preset in json["presets"][list]
                .as_array()
                .expect("an array of presets")
            {
                assert!(preset["name"].is_string(), "{preset}");
                assert!(preset["modified"].is_boolean(), "{preset}");
            }
        }
        assert!(
            json["selected_preset"].is_string() || json["selected_preset"].is_null(),
            "{json}"
        );
        // `OutputDevices []string`: one object in it and the whole document fails to decode.
        for device in json["output_devices"]
            .as_array()
            .expect("an array of devices")
        {
            assert!(device.is_string(), "output_devices: {json}");
        }
        assert!(
            json["selected_output"].is_string() || json["selected_output"].is_null(),
            "{json}"
        );
        let equalizer = &json["equalizer"];
        assert!(equalizer["num_bands"].is_u64(), "{equalizer}");
        for key in ["master_gain", "volume_leveling", "filter_q", "balance"] {
            assert!(equalizer[key].is_number(), "equalizer.{key}: {equalizer}");
        }
        for band in equalizer["bands"].as_array().expect("an array of bands") {
            assert!(band["index"].is_u64(), "{band}");
            assert!(band["frequency"].is_number(), "{band}");
            assert!(band["gain"].is_number(), "{band}");
        }
        for key in ["clarity", "ambience", "surround", "dynamicboost", "bass"] {
            assert!(json["effects"][key].is_number(), "effects.{key}: {json}");
        }
    }

    #[test]
    fn the_json_is_a_superset_of_what_upstreams_status_writes_and_names_its_schema() {
        let mut a = app_with_presets("upstream-shape");
        a.receive(crossfx_core::messages::AudioToUi::Devices(mixed_devices()));
        let json = status(&mut a);
        assert_eq!(json["schema"].as_u64(), Some(u64::from(STATUS_SCHEMA)));
        assert_eq!(STATUS_SCHEMA, 1);
        assert_upstream_shape(&json);
        assert_eq!(
            json["output_devices"].as_array().map(Vec::len),
            Some(2),
            "both outputs, so every element was looked at: {json}"
        );
        assert_eq!(json["equalizer"]["num_bands"].as_u64(), Some(10));
        assert_eq!(
            json["equalizer"]["bands"].as_array().map(Vec::len),
            Some(10)
        );
        assert_eq!(json["selected_preset"], json["output"]["preset"]);

        // And with nothing listed and nothing selected, it still decodes.
        let mut bare = app();
        assert_upstream_shape(&status(&mut bare));
    }

    /// `fxmcp`'s `Status` (the original's `fxmcp/internal/fxsound/status.go:18-72`), field for
    /// field, in the serde types that take what the Go types take: a key of another JSON kind fails
    /// the decode, as it fails `json.Unmarshal` of the whole document. Go reads a `null` string as
    /// the empty one, hence the `Option`s.
    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamStatus {
        version: String,
        power: bool,
        presets: UpstreamPresets,
        selected_preset: Option<String>,
        output_devices: Vec<String>,
        selected_output: Option<String>,
        equalizer: UpstreamEqualizer,
        effects: UpstreamEffects,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamPresets {
        built_in: Vec<UpstreamPreset>,
        user_defined: Vec<UpstreamPreset>,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamPreset {
        name: String,
        modified: bool,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamEqualizer {
        num_bands: i64,
        master_gain: f64,
        volume_leveling: f64,
        filter_q: f64,
        balance: f64,
        bands: Vec<UpstreamBand>,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamBand {
        index: i64,
        frequency: f64,
        gain: f64,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code, reason = "decoding is the test; nothing reads the fields")]
    struct UpstreamEffects {
        clarity: f64,
        ambience: f64,
        surround: f64,
        dynamicboost: f64,
        bass: f64,
    }

    #[test]
    fn the_json_decodes_into_the_status_type_fxmcp_reads_upstreams_into() {
        let mut a = app_with_presets("upstream-decode");
        a.receive(crossfx_core::messages::AudioToUi::Devices(mixed_devices()));
        run(&mut a, &[Command::Effects(vec![(Effect::Bass, 7.5)])]);
        let text = run(&mut a, &[Command::Status { json: true }]).stdout;
        let decoded: UpstreamStatus = serde_json::from_str(&text).expect("status.go's Status");
        assert_eq!(
            decoded.output_devices,
            [
                "Ryzen HD Audio Controller Analogue Stereo",
                "fifine Microphone Analogue Stereo"
            ]
        );

        let mut bare = app();
        let text = run(&mut bare, &[Command::Status { json: true }]).stdout;
        let decoded: UpstreamStatus = serde_json::from_str(&text).expect("status.go's Status");
        assert!(decoded.output_devices.is_empty());
    }

    #[test]
    fn an_effect_set_to_a_fraction_reads_back_as_set_under_both_names() {
        // `--set_effect=bass:7.5` read back as 8 in 0.3.0 (review item U14).
        let mut a = app();
        run(
            &mut a,
            &[Command::Effects(vec![
                (Effect::Bass, 7.5),
                (Effect::Fidelity, 3.3),
                (Effect::DynamicBoost, 6.0),
            ])],
        );
        let json = status(&mut a);
        let effects = &json["effects"];
        assert_eq!(effects["bass"].as_f64(), Some(7.5));
        assert_eq!(
            effects["fidelity"].as_f64(),
            Some(3.3),
            "not 3.299999952316284"
        );
        assert_eq!(effects["clarity"], effects["fidelity"]);
        assert_eq!(
            effects["dynamic_boost"].as_i64(),
            Some(6),
            "a whole value stays whole"
        );
        assert_eq!(effects["dynamicboost"], effects["dynamic_boost"]);
        let lines = status_lines(&mut a);
        assert_eq!(line(&lines, "bass"), "7.5");
        assert_eq!(line(&lines, "dynamic_boost"), "6");
    }

    #[test]
    fn a_level_is_whole_when_it_is_whole_and_exact_when_it_is_not() {
        let json = |value: f32| serde_json::to_string(&Level(value)).expect("serialises");
        assert_eq!(json(7.0), "7");
        assert_eq!(json(-6.0), "-6");
        assert_eq!(json(-0.0), "0");
        assert_eq!(json(7.5), "7.5");
        assert_eq!(json(0.93), "0.93");
        assert_eq!(json(f32::NAN), "0.0");
        assert_eq!(Level(-0.5).to_string(), "-0.5");
        assert_eq!(Level(10.0).to_string(), "10");
    }

    #[test]
    fn the_presets_of_each_lane_are_split_into_built_in_and_user_defined() {
        let tag = "preset-lists";
        let mut a = app_with_presets(tag);
        let first = a.state.presets[0].name.clone();
        run(&mut a, &[preset(PresetCommand::Select(first))]);
        run(&mut a, &[Command::BandGains(vec![(0, 6.0)])]);
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Mine".into()))]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        run(&mut a, &[Command::BandGains(vec![(0, -2.0)])]);

        let names = |lists: &Value, list: &str| -> Vec<(String, bool)> {
            lists[list]
                .as_array()
                .expect("an array")
                .iter()
                .map(|p| {
                    (
                        p["name"].as_str().expect("a name").to_owned(),
                        p["modified"].as_bool().expect("a flag"),
                    )
                })
                .collect()
        };
        let json = status(&mut a);
        let output = &json["output_presets"];
        assert_eq!(
            names(output, "built_in"),
            [("Alpha".to_owned(), false), ("Beta".to_owned(), false)]
        );
        assert_eq!(names(output, "user_defined"), [("Mine".to_owned(), true)]);
        assert_eq!(json["presets"], *output, "the edit direction's");
        assert_eq!(json["selected_preset"], "Mine", "without the `*`");
        assert_eq!(
            names(&json["input_presets"], "built_in"),
            [
                ("Clean Voice".to_owned(), false),
                ("Flat Voice".to_owned(), false)
            ]
        );

        // The other way round, and the speakers' list keeps its unsaved changes off screen.
        run(&mut a, &[Command::EditDirection(DeviceDirection::Input)]);
        let json = status(&mut a);
        assert_eq!(json["presets"], json["input_presets"]);
        assert_eq!(
            names(&json["output_presets"], "user_defined"),
            [("Mine".to_owned(), true)]
        );
        assert_eq!(json["selected_preset"], json["input"]["preset"]);
    }

    #[test]
    fn the_device_lists_follow_the_priority_list_and_say_which_devices_are_present() {
        use crossfx_core::messages::AudioToUi;
        let mut a = app();
        a.receive(AudioToUi::Devices(mixed_devices()));
        // The fifine unplugged: the list still knows both halves of it.
        let without_fifine: Vec<AudioDevice> = mixed_devices()
            .into_iter()
            .filter(|d| !d.name.contains("fifine"))
            .collect();
        a.receive(AudioToUi::Devices(without_fifine));
        run(
            &mut a,
            &[Command::Output(OutputCommand::Select(
                "alsa_output.pci".into(),
            ))],
        );

        let json = status(&mut a);
        let devices = |key: &str| -> Vec<(String, String, bool)> {
            json[key]
                .as_array()
                .expect("an array")
                .iter()
                .map(|d| {
                    (
                        d["node_name"].as_str().expect("a node name").to_owned(),
                        d["description"].as_str().expect("a description").to_owned(),
                        d["present"].as_bool().expect("a flag"),
                    )
                })
                .collect()
        };
        let outputs = devices("output_device_list");
        assert_eq!(
            outputs
                .iter()
                .map(|(name, _, present)| (name.as_str(), *present))
                .collect::<Vec<_>>(),
            [("alsa_output.pci", true), ("alsa_output.usb-fifine", false)]
        );
        assert_eq!(
            outputs[1].1, "fifine Microphone Analogue Stereo",
            "the description last seen"
        );
        let inputs = devices("input_device_list");
        assert_eq!(inputs.len(), 2, "{inputs:?}");
        assert!(
            inputs
                .iter()
                .all(|(name, ..)| name.starts_with("alsa_input."))
        );
        // The original's lists: the names of the devices there are, the unplugged one left out.
        assert_eq!(
            json["output_devices"],
            serde_json::json!(["Ryzen HD Audio Controller Analogue Stereo"])
        );
        assert_eq!(
            json["input_devices"],
            serde_json::json!(["Ryzen HD Audio Controller Analogue Stereo"])
        );
        assert_eq!(
            json["selected_output"],
            "Ryzen HD Audio Controller Analogue Stereo"
        );
        assert_eq!(json["selected_output"], json["output"]["device"]);
        assert_eq!(json["selected_input"], json["input"]["device"]);
    }

    #[test]
    fn a_device_the_priority_list_has_not_learnt_yet_is_listed_after_the_ones_it_has() {
        use crossfx_core::messages::AudioToUi;
        let mut a = app();
        let pci = |d: &AudioDevice| d.name.ends_with(".pci");
        a.receive(AudioToUi::Devices(
            mixed_devices().into_iter().filter(pci).collect(),
        ));
        // A list the controller has not learnt from yet, the newcomer first.
        let (mut devices, known): (Vec<AudioDevice>, Vec<AudioDevice>) =
            mixed_devices().into_iter().partition(|d| !pci(d));
        devices.extend(known);
        a.state.devices = devices;

        let json = status(&mut a);
        for (key, expected) in [
            (
                "output_device_list",
                ["alsa_output.pci", "alsa_output.usb-fifine"],
            ),
            (
                "input_device_list",
                ["alsa_input.pci", "alsa_input.usb-fifine"],
            ),
        ] {
            let listed: Vec<(&str, bool)> = json[key]
                .as_array()
                .expect("an array")
                .iter()
                .map(|d| {
                    (
                        d["node_name"].as_str().expect("a node name"),
                        d["present"].as_bool().expect("a flag"),
                    )
                })
                .collect();
            assert_eq!(listed, [(expected[0], true), (expected[1], true)], "{key}");
        }
        assert_eq!(
            json["output_devices"],
            serde_json::json!([
                "Ryzen HD Audio Controller Analogue Stereo",
                "fifine Microphone Analogue Stereo"
            ]),
            "the original's list, in the same order"
        );
    }

    #[test]
    fn the_first_and_last_band_report_the_wider_range_the_window_tunes_them_over() {
        // 0.4.0 audit R6: 46..85 Hz and 11768..20000 Hz on ten bands, where the original reports
        // 62.5..85 and 11768..16000.
        let mut a = app();
        run(&mut a, &[Command::NumBands(10)]);
        let json = status(&mut a);
        let bands = &json["equalizer"]["bands"];
        assert_eq!(bands[0]["min_frequency"].as_f64(), Some(46.0));
        assert_eq!(bands[0]["max_frequency"].as_f64(), Some(85.0));
        assert_eq!(bands[9]["min_frequency"].as_f64(), Some(11768.0));
        assert_eq!(bands[9]["max_frequency"].as_f64(), Some(20000.0));
        assert_eq!(
            bands[1]["min_frequency"].as_f64(),
            Some(86.0),
            "inner bands as in the original"
        );
    }

    #[test]
    fn each_band_reports_the_range_the_windows_frequency_slider_allows() {
        let mut a = app();
        run(
            &mut a,
            &[
                Command::MasterGain(-3.0),
                Command::Balance(2.0),
                Command::VolumeLeveling(1.5),
                Command::BandGains(vec![(2, 4.5)]),
            ],
        );
        for count in [10_usize, 5, 15, 20, 31] {
            run(&mut a, &[Command::NumBands(count as u32)]);
            let json = status(&mut a);
            let equalizer = &json["equalizer"];
            assert_eq!(equalizer["num_bands"].as_u64(), Some(count as u64));
            let bands = equalizer["bands"].as_array().expect("an array");
            assert_eq!(bands.len(), count);
            for (index, band) in bands.iter().enumerate() {
                let (low, high) =
                    crossfx_ui::widgets::equalizer::band_frequency_range(index, count);
                assert_eq!(band["index"].as_u64(), Some(index as u64));
                assert_eq!(band["min_frequency"].as_f64(), Some(exact(low)), "{band}");
                assert_eq!(band["max_frequency"].as_f64(), Some(exact(high)), "{band}");
                let frequency = band["frequency"].as_f64().expect("a frequency");
                assert!(
                    (exact(low)..=exact(high)).contains(&frequency),
                    "{count} bands: {band}"
                );
                assert_eq!(
                    band["frequency"].as_f64(),
                    Some(exact(a.state.eq_bands[index].center_hz))
                );
            }
        }
        let json = status(&mut a);
        let equalizer = &json["equalizer"];
        assert_eq!(
            equalizer["bands"][30]["max_frequency"].as_f64(),
            Some(20_000.0)
        );
        assert_eq!(equalizer["master_gain"].as_i64(), Some(-3));
        assert_eq!(equalizer["balance"].as_i64(), Some(2));
        assert_eq!(equalizer["volume_leveling"].as_f64(), Some(1.5));
        assert_eq!(equalizer["filter_q"], json["filter_q"]);
        assert_eq!(
            json["master_gain_db"].as_i64(),
            Some(-3),
            "the gain stage's own key, in whole decibels"
        );
    }

    #[test]
    fn the_json_has_a_block_per_lane_the_edit_direction_and_the_microphone_meters() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        run(
            &mut a,
            &[
                Command::Output(OutputCommand::Select("alsa_output.pci".into())),
                Command::Input(InputCommand::Select("alsa_input.usb-fifine".into())),
            ],
        );
        a.state.voice_probability = 0.934;
        a.state.noise_floor_db = -42.04;
        a.state.denoise_reduction_db = 18.25;
        a.state.gate_reduction_db = 3.0;
        a.state.denoise_running = true;
        a.state.echo_cancel_running = true;
        a.state.input_active = true;

        let json = status(&mut a);
        assert_eq!(
            json["edit_direction"], "input",
            "the last device picked is the one edited"
        );

        let output = &json["output"];
        assert_eq!(output["enabled"], true);
        assert_eq!(
            output["device"],
            "Ryzen HD Audio Controller Analogue Stereo"
        );
        assert_eq!(output["node_name"], "alsa_output.pci");
        assert_eq!(output["active"], false);
        assert!(output.get("preset").is_some(), "{json}");

        let input = &json["input"];
        assert_eq!(input["enabled"], true);
        assert_eq!(input["device"], "fifine Microphone Analogue Stereo");
        assert_eq!(input["node_name"], "alsa_input.usb-fifine");
        assert_eq!(input["active"], true);
        assert_eq!(input["noise_suppression"], "preset");
        assert!(input.get("preset").is_some(), "{json}");
        assert_eq!(
            json["device"], input["device"],
            "`device` is the edit direction's"
        );

        let meters = &json["input_meters"];
        assert_eq!(meters["voice_probability"].as_f64(), Some(0.93));
        assert_eq!(meters["noise_floor_db"].as_f64(), Some(-42.0));
        assert_eq!(meters["denoise_reduction_db"].as_f64(), Some(18.3));
        assert_eq!(meters["gate_reduction_db"].as_f64(), Some(3.0));
        assert_eq!(meters["compressor_reduction_db"].as_f64(), Some(0.0));
        assert_eq!(meters["deesser_reduction_db"].as_f64(), Some(0.0));
        assert_eq!(meters["denoise_running"], true);
        assert_eq!(meters["deesser_running"], false);

        assert_eq!(json["echo_cancel"]["on"], false);
        assert_eq!(json["echo_cancel"]["running"], true);
    }

    #[test]
    fn a_noise_floor_that_has_not_been_measured_is_null_rather_than_full_scale() {
        // `0.0` is what the meters hold before the first measurement; reporting it would tell a
        // status bar that the room is at 0 dBFS. With no microphone delivering there is nothing
        // to measure either, whatever the field last held.
        let mut a = app();
        a.state.input_active = true;
        a.state.noise_floor_db = 0.0;
        assert!(status(&mut a)["input_meters"]["noise_floor_db"].is_null());
        let lines = status_lines(&mut a);
        assert_eq!(line(&lines, "input_noise_floor"), "(none)");
        a.state.noise_floor_db = f32::NAN;
        assert!(status(&mut a)["input_meters"]["noise_floor_db"].is_null());

        a.state.noise_floor_db = -61.26;
        a.state.input_active = false;
        assert!(status(&mut a)["input_meters"]["noise_floor_db"].is_null());
        a.state.input_active = true;
        assert_eq!(
            status(&mut a)["input_meters"]["noise_floor_db"].as_f64(),
            Some(-61.3)
        );
        assert_eq!(line(&status_lines(&mut a), "input_noise_floor"), "-61.3 dB");
    }

    #[test]
    fn a_detached_lane_reports_null_and_disabled() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_input.pci".into(),
            ))],
        );
        assert_eq!(status(&mut a)["input"]["enabled"], true);

        run(&mut a, &[Command::Input(InputCommand::Detach)]);
        let json = status(&mut a);
        assert_eq!(json["input"]["enabled"], false);
        assert!(json["input"]["device"].is_null());
        assert!(json["input"]["node_name"].is_null());
        assert_eq!(line(&status_lines(&mut a), "input"), "(none)");
    }

    fn echo_stats(
        echo_heard: Option<bool>,
        removed_db: Option<f32>,
    ) -> crossfx_core::messages::EchoCancelStats {
        crossfx_core::messages::EchoCancelStats {
            far_end: "Headphones (Realtek)".into(),
            far_end_from: "call application".into(),
            floor_db: Some(-71.26),
            echo_heard,
            removed_db,
            echo_removed: echo_heard.filter(|heard| *heard),
            echo_left: false,
            gain_capped: true,
            erle_db: Some(8.04),
            delay_ms: Some(120),
            converged: false,
            echo_found: true,
            non_finite_samples: 3,
            delay_hint_ms: Some(96),
            far_fifo: crossfx_core::messages::EchoFarFifo {
                packets: 4_000,
                gap_frames: 480,
                late_frames: 96,
                dropped_frames: 12,
                jumps: 1,
                discontinuities: 2,
                quiet_spells: 3,
                ppm: 41.26,
                fill_ms: 13.42,
                set_point_ms: 13.375,
            },
        }
    }

    #[test]
    fn the_echo_cancellers_findings_are_added_to_the_json_and_after_its_line() {
        let mut a = app();
        // Asked for and not running: the engine's reason, and no findings.
        let mut pane = a.settings_state();
        a.handle_settings(
            &crossfx_ui::dialogs::settings::SettingsAction::SetEchoCancel(true),
            &mut pane,
        );
        a.receive(crossfx_core::messages::AudioToUi::EchoCancel {
            running: false,
            detail: "no device to take the echo from".into(),
        });
        let json = status(&mut a);
        let echo = &json["echo_cancel"];
        assert_eq!(echo["on"], true);
        assert_eq!(echo["running"], false);
        assert_eq!(echo["detail"], "no device to take the echo from");
        for key in [
            "far_end",
            "far_end_from",
            "echo_heard",
            "removed_db",
            "echo_removed",
            "floor_db",
            "erle_db",
            "delay_ms",
            "delay_hint_ms",
            "far_fifo",
        ] {
            assert!(echo[key].is_null(), "{key}: {echo}");
        }
        for key in ["echo_left", "gain_capped", "converged", "echo_found"] {
            assert_eq!(echo[key], false, "{key}: {echo}");
        }
        assert_eq!(echo["non_finite_samples"], 0);
        assert_eq!(line(&status_lines(&mut a), "echo_cancel"), "on, stopped");

        // Running, with a second of findings: every key, rounded to a tenth of a decibel.
        a.receive(crossfx_core::messages::AudioToUi::EchoCancel {
            running: true,
            detail: String::new(),
        });
        a.receive(crossfx_core::messages::AudioToUi::EchoCancelStats(
            echo_stats(Some(true), Some(24.46)),
        ));
        let json = status(&mut a);
        let echo = &json["echo_cancel"];
        assert_eq!(echo["running"], true);
        assert_eq!(echo["detail"], "");
        assert_eq!(echo["far_end"], "Headphones (Realtek)");
        assert_eq!(echo["far_end_from"], "call application");
        assert_eq!(echo["echo_heard"], true);
        assert_eq!(echo["echo_removed"], true);
        assert_eq!(echo["echo_left"], false);
        assert_eq!(echo["removed_db"].as_f64(), Some(24.5));
        assert_eq!(echo["floor_db"].as_f64(), Some(-71.3));
        assert_eq!(echo["erle_db"].as_f64(), Some(8.0));
        assert_eq!(echo["delay_ms"], 120);
        assert_eq!(echo["gain_capped"], true);
        assert_eq!(echo["converged"], false);
        assert_eq!(echo["echo_found"], true);
        assert_eq!(echo["non_finite_samples"], 3);
        // The delay hint beside AEC3's delay, and the far FIFO (review a1, a4).
        assert_eq!(echo["delay_hint_ms"], 96);
        let fifo = &echo["far_fifo"];
        assert_eq!(fifo["packets"], 4_000);
        assert_eq!(fifo["gap_frames"], 480);
        assert_eq!(fifo["late_frames"], 96);
        assert_eq!(fifo["dropped_frames"], 12);
        assert_eq!(fifo["jumps"], 1);
        assert_eq!(fifo["discontinuities"], 2);
        assert_eq!(fifo["quiet_spells"], 3);
        assert_eq!(fifo["ppm"].as_f64(), Some(41.3));
        assert_eq!(fifo["fill_ms"].as_f64(), Some(13.4));
        assert_eq!(fifo["set_point_ms"].as_f64(), Some(13.4));
        // The line keeps `on, running` first, as scripts grep it.
        assert_eq!(
            line(&status_lines(&mut a), "echo_cancel"),
            "on, running, far end Headphones (Realtek), removed 24.5 dB, delay 120 ms, hint 96 ms, \
             gain capped"
        );

        // Nothing judged yet; nothing heard; an echo left in.
        a.receive(crossfx_core::messages::AudioToUi::EchoCancelStats(
            echo_stats(None, None),
        ));
        assert!(line(&status_lines(&mut a), "echo_cancel").contains(", removed -, delay 120 ms"));
        a.receive(crossfx_core::messages::AudioToUi::EchoCancelStats(
            echo_stats(Some(false), None),
        ));
        assert!(line(&status_lines(&mut a), "echo_cancel").contains(", no echo heard,"));
        let mut left = echo_stats(Some(true), Some(3.1));
        left.echo_left = true;
        left.echo_removed = Some(false);
        left.delay_ms = None;
        a.receive(crossfx_core::messages::AudioToUi::EchoCancelStats(left));
        let lines = status_lines(&mut a);
        let text = line(&lines, "echo_cancel");
        assert!(
            text.ends_with(", removed 3.1 dB, delay -, hint 96 ms, echo left, gain capped"),
            "{text}"
        );
        assert_eq!(status(&mut a)["echo_cancel"]["echo_left"], true);

        // Stopped again: the findings are gone with it.
        a.receive(crossfx_core::messages::AudioToUi::EchoCancel {
            running: false,
            detail: "waiting for the speakers".into(),
        });
        let json = status(&mut a);
        assert!(json["echo_cancel"]["far_end"].is_null());
        assert_eq!(json["echo_cancel"]["detail"], "waiting for the speakers");
        assert_eq!(line(&status_lines(&mut a), "echo_cancel"), "on, stopped");
    }

    #[test]
    fn pc_sound_in_the_microphone_is_in_the_json_and_its_line_when_on_or_blocked() {
        let mut a = app();
        // Off by default: the JSON carries it, the text report leaves it out.
        let json = status(&mut a);
        assert_eq!(json["pc_sound_in_mic"]["on"], false);
        assert_eq!(json["pc_sound_in_mic"]["running"], false);
        assert_eq!(json["pc_sound_in_mic"]["detail"], "");
        assert!(
            !status_report(&a)
                .lines()
                .any(|line| line.starts_with("pc_sound_in_mic:")),
            "{}",
            status_report(&a)
        );
        // On and blocked by isolation: the stable reason key in JSON and text.
        let mut pane = a.settings_state();
        a.handle_settings(
            &crossfx_ui::dialogs::settings::SettingsAction::SetPcSoundInMic(true),
            &mut pane,
        );
        a.receive(crossfx_core::messages::AudioToUi::PcSoundInMic {
            running: false,
            detail: "old_windows".into(),
        });
        let json = status(&mut a);
        assert_eq!(json["pc_sound_in_mic"]["on"], true);
        assert_eq!(json["pc_sound_in_mic"]["running"], false);
        assert_eq!(json["pc_sound_in_mic"]["detail"], "old_windows");
        assert_eq!(
            line(&status_lines(&mut a), "pc_sound_in_mic"),
            "on, stopped (old_windows)"
        );
        // Mixing: no detail.
        a.receive(crossfx_core::messages::AudioToUi::PcSoundInMic {
            running: true,
            detail: String::new(),
        });
        assert_eq!(
            line(&status_lines(&mut a), "pc_sound_in_mic"),
            "on, running"
        );
        assert_eq!(status(&mut a)["pc_sound_in_mic"]["running"], true);
        // Idle while no recording program runs: stopped with the stable reason key.
        a.receive(crossfx_core::messages::AudioToUi::PcSoundInMic {
            running: false,
            detail: "idle".into(),
        });
        assert_eq!(
            line(&status_lines(&mut a), "pc_sound_in_mic"),
            "on, stopped (idle)"
        );
        assert_eq!(STATUS_SCHEMA, 1, "an added key leaves the schema alone");
    }

    #[test]
    fn the_status_says_whether_the_microphone_is_captured_raw() {
        // The owner's answer of 2026-11-23, «Сразу RAW»: `input.raw` and the `input_raw:` line,
        // added beside the schema-1 keys; `null` / `(none)` while the lane has no stream.
        let mut a = app();
        let json = status(&mut a);
        assert!(json["input"]["raw"].is_null(), "{json}");
        assert!(
            json["output"].get("raw").is_none(),
            "the microphone's alone"
        );
        assert_eq!(line(&status_lines(&mut a), "input_raw"), "(none)");
        for (raw, text) in [(true, "on"), (false, "off")] {
            a.receive(crossfx_core::messages::AudioToUi::Status {
                direction: DeviceDirection::Input,
                status: crossfx_core::AudioStatus {
                    capture_raw: Some(raw),
                    ..crossfx_core::AudioStatus::default()
                },
            });
            let json = status(&mut a);
            assert_eq!(json["input"]["raw"], raw, "{json}");
            assert_eq!(line(&status_lines(&mut a), "input_raw"), text);
        }
        // The output lane's status leaves the microphone's alone.
        a.receive(crossfx_core::messages::AudioToUi::Status {
            direction: DeviceDirection::Output,
            status: crossfx_core::AudioStatus::default(),
        });
        assert_eq!(status(&mut a)["input"]["raw"], false);
        let mut printed = std::collections::BTreeSet::new();
        key_paths(&status(&mut a), "", &mut printed);
        assert!(printed.contains("input.raw"), "{printed:?}");
        assert_eq!(STATUS_SCHEMA, 1, "an added key leaves the schema alone");
    }

    #[test]
    fn every_key_the_echo_canceller_added_is_printed_beside_schema_ones() {
        let json = status(&mut app());
        let mut printed = std::collections::BTreeSet::new();
        key_paths(&json, "", &mut printed);
        for key in [
            "echo_cancel.detail",
            "echo_cancel.far_end",
            "echo_cancel.far_end_from",
            "echo_cancel.echo_left",
            "echo_cancel.echo_heard",
            "echo_cancel.removed_db",
            "echo_cancel.echo_removed",
            "echo_cancel.gain_capped",
            "echo_cancel.floor_db",
            "echo_cancel.erle_db",
            "echo_cancel.delay_ms",
            "echo_cancel.converged",
            "echo_cancel.echo_found",
            "echo_cancel.non_finite_samples",
            "echo_cancel.delay_hint_ms",
            "echo_cancel.far_fifo",
        ] {
            assert!(printed.contains(key), "{key} missing: {printed:?}");
        }
        assert_eq!(STATUS_SCHEMA, 1, "added keys leave the schema alone");
    }

    #[test]
    fn the_status_lines_name_both_lanes_their_presets_and_the_microphone() {
        let mut a = app_with_presets("status-lines");
        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        run(
            &mut a,
            &[
                Command::Input(InputCommand::Select("alsa_input.pci".into())),
                Command::Preset(PresetCommand::Select("Flat Voice".into())),
                Command::Output(OutputCommand::Select("alsa_output.usb-fifine".into())),
                Command::Preset(PresetCommand::Select("Beta".into())),
                Command::NoiseSuppression(NoiseSuppressionOverride::Strong),
            ],
        );
        let lines = status_lines(&mut a);
        assert_eq!(line(&lines, "output"), "fifine Microphone Analogue Stereo");
        assert_eq!(
            line(&lines, "input"),
            "Ryzen HD Audio Controller Analogue Stereo"
        );
        assert_eq!(line(&lines, "output_preset"), "Beta");
        assert_eq!(line(&lines, "input_preset"), "Flat Voice");
        assert_eq!(
            line(&lines, "preset"),
            "Beta",
            "`preset` is the edit direction's"
        );
        assert_eq!(line(&lines, "direction"), "output");
        assert_eq!(line(&lines, "noise_suppression"), "strong");
        assert_eq!(line(&lines, "input_denoise"), "strong, stopped");
        assert_eq!(line(&lines, "echo_cancel"), "off, stopped");
        for key in [
            "version",
            "power",
            "audio",
            "view",
            "theme",
            "master_gain",
            "balance",
            "volume_leveling",
            "filter_q",
            "eq",
            "sample_rate",
            "channels",
            "ring",
            "input_voice_probability",
            "input_noise_floor",
            "input_denoise_reduction",
            "input_gate_reduction",
            "input_compressor_reduction",
            "input_deesser_reduction",
        ] {
            line(&lines, key);
        }
        // Every key once: a grep for `^input:` must not also catch a telemetry line.
        let mut keys: Vec<&str> = lines.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort_unstable();
        let count = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), count, "a key is printed twice: {lines:?}");

        // And the JSON says the same.
        let json = status(&mut a);
        assert_eq!(json["output"]["preset"], "Beta");
        assert_eq!(json["input"]["preset"], "Flat Voice");
        assert_eq!(json["input"]["denoise_level"], "strong");
    }

    #[test]
    fn a_device_name_with_a_quote_in_it_cannot_break_the_json() {
        // A device description is whatever the hardware calls itself and a preset name is whatever
        // the user typed; neither is this program's to trust.
        let mut a = app();
        let awkward = "Bob\"s \\ Mic\ttab\u{1}";
        a.state.devices = vec![AudioDevice {
            id: 1,
            name: "node".to_owned(),
            description: awkward.to_owned(),
            is_default: true,
            direction: DeviceDirection::Output,
            form_factor: "microphone".into(),
            is_virtual: false,
        }];
        a.state.selected_output = Some(0);

        let json = status(&mut a);
        assert_eq!(json["device"], awkward);
        assert_eq!(json["output"]["device"], awkward);
    }

    #[test]
    fn status_reports_the_live_state_as_greppable_lines() {
        let mut a = app();
        run(&mut a, &[Command::Effects(vec![(Effect::Bass, 7.0)])]);
        let outcome = run(&mut a, &[Command::Status { json: false }]);

        assert!(outcome.stdout.contains("power: on"));
        assert!(outcome.stdout.contains("bass: 7"));
        assert!(outcome.stdout.contains("audio: unavailable"));
        // Every line is `key: value`.
        assert!(outcome.stdout.lines().all(|l| l.contains(": ")));
    }

    #[test]
    fn selecting_an_output_matches_the_node_name_or_the_description() {
        let mut a = app();
        a.state.devices = vec![
            AudioDevice {
                id: 1,
                name: "alsa_output.pci-0000_00_1f.3".into(),
                description: "Built-in Speakers".into(),
                is_default: true,
                direction: crossfx_core::DeviceDirection::Output,
                form_factor: "speaker".into(),
                is_virtual: false,
            },
            AudioDevice {
                id: 2,
                name: "bluez_output.AA_BB".into(),
                description: "Headphones".into(),
                is_default: false,
                direction: crossfx_core::DeviceDirection::Output,
                form_factor: "speaker".into(),
                is_virtual: false,
            },
        ];

        run(
            &mut a,
            &[Command::Output(OutputCommand::Select("Headphones".into()))],
        );
        assert_eq!(a.state.selected_device(), Some(1));

        run(
            &mut a,
            &[Command::Output(OutputCommand::Select(
                "alsa_output.pci-0000_00_1f.3".into(),
            ))],
        );
        assert_eq!(a.state.selected_device(), Some(0));

        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(a.state.selected_device(), Some(1));
    }

    fn device(
        id: u32,
        name: &str,
        description: &str,
        direction: crossfx_core::DeviceDirection,
    ) -> AudioDevice {
        AudioDevice {
            id,
            name: name.into(),
            description: description.into(),
            is_default: false,
            direction,
            form_factor: "speaker".into(),
            is_virtual: false,
        }
    }

    /// The development machine's graph: two sinks and two sources, with the USB microphone's sink
    /// and source sharing one description — published outputs first, then inputs, as the engine
    /// groups them.
    fn mixed_devices() -> Vec<AudioDevice> {
        use crossfx_core::DeviceDirection::{Input, Output};
        vec![
            device(
                57,
                "alsa_output.pci",
                "Ryzen HD Audio Controller Analogue Stereo",
                Output,
            ),
            device(
                55,
                "alsa_output.usb-fifine",
                "fifine Microphone Analogue Stereo",
                Output,
            ),
            device(
                56,
                "alsa_input.usb-fifine",
                "fifine Microphone Analogue Stereo",
                Input,
            ),
            device(
                58,
                "alsa_input.pci",
                "Ryzen HD Audio Controller Analogue Stereo",
                Input,
            ),
        ]
    }

    #[test]
    fn output_naming_a_microphone_is_refused_and_switches_no_lane_on() {
        use crossfx_core::DeviceDirection::{Input, Output};
        let mut a = app();
        a.state.devices = mixed_devices();

        // The node name is unambiguous and names a source: nothing `--output` can select. Taken as
        // `--input` it would switch the input lane on and send it to that microphone, which is not
        // what the line asked for; refused, saying which option selects it.
        let outcome = run(
            &mut a,
            &[Command::Output(OutputCommand::Select(
                "alsa_input.usb-fifine".into(),
            ))],
        );
        assert!(outcome.failed, "{outcome:?}");
        assert_eq!(
            outcome.stderr,
            "\"alsa_input.usb-fifine\" is a microphone, not a playback device; --input selects it"
        );
        assert_eq!(a.state.selected_input, None, "the input lane stays off");
        assert!(!a.settings().lane_enabled(Input));
        assert_eq!(
            a.state.selected_output, None,
            "the speakers were not touched"
        );
        assert_eq!(a.state.direction, Output);

        // The shared description matches the output for `--output` — so a description alone never
        // lands on the microphone by accident — and leaves the input lane where it was: on the
        // microphone `--input` selected first, which neither the refusal above nor this clears.
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_input.usb-fifine".into(),
            ))],
        );
        assert!(outcome.stderr.is_empty() && !outcome.failed, "{outcome:?}");
        assert_eq!(a.state.selected_input, Some(2));
        assert!(a.settings().lane_enabled(Input));
        let outcome = run(
            &mut a,
            &[Command::Output(OutputCommand::Select(
                "fifine Microphone Analogue Stereo".into(),
            ))],
        );
        assert!(outcome.stderr.is_empty(), "{:?}", outcome.stderr);
        assert_eq!(a.state.selected_output, Some(1));
        assert_eq!(
            a.state.selected_input,
            Some(2),
            "the microphone stays selected"
        );
        assert!(a.settings().lane_enabled(Input), "and its lane stays on");
        assert_eq!(a.state.direction, Output);
    }

    #[test]
    fn input_takes_the_microphone_when_a_description_is_shared_with_a_sink() {
        let mut a = app();
        a.state.devices = mixed_devices();
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "fifine Microphone Analogue Stereo".into(),
            ))],
        );
        assert!(outcome.stderr.is_empty() && !outcome.failed, "{outcome:?}");
        assert_eq!(a.state.selected_input, Some(2));
        assert_eq!(a.state.selected_output, None);
        assert_eq!(a.state.direction, DeviceDirection::Input);
    }

    #[test]
    fn input_naming_a_speaker_is_refused_rather_than_guessed_at() {
        let mut a = app();
        a.state.devices = mixed_devices();
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_output.pci".into(),
            ))],
        );
        assert!(outcome.failed);
        assert!(outcome.stderr.contains("--output"), "{:?}", outcome.stderr);
        assert_eq!(a.state.selected_input, None);
        assert_eq!(a.state.selected_output, None);
    }

    #[test]
    fn an_unknown_microphone_fails_once_the_list_exists_and_waits_before() {
        let mut a = app();
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select("Jabra".into()))],
        );
        assert!(!outcome.failed, "no list yet: held, not refused");

        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select("Jabra".into()))],
        );
        assert!(outcome.failed);
        assert!(outcome.stderr.contains("no microphone is called \"Jabra\""));
    }

    /// Review C, e27-1: a refused device leaves the edit direction where it was, so the gains,
    /// effects and preset after it would land on the other lane. The rest of the line is not done.
    #[test]
    fn a_refused_device_stops_its_line() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        let before = a.state.master_gain_db;
        let bass = a.state.effect(Effect::Bass);
        let outcome = run(
            &mut a,
            &[
                Command::Input(InputCommand::Select("Jabra".into())),
                Command::MasterGain(12.0),
                Command::Effects(vec![(Effect::Bass, 10.0)]),
            ],
        );
        assert!(outcome.failed);
        assert!(
            outcome
                .stderr
                .contains("no microphone is called \"Jabra\"; nothing after it on the line"),
            "{:?}",
            outcome.stderr
        );
        assert_eq!(a.state.master_gain_db, before, "the speakers' gain moved");
        assert_eq!(
            a.state.effect(Effect::Bass),
            bass,
            "the speakers' bass moved"
        );

        // A microphone named on --output is refused the same way.
        let outcome = run(
            &mut a,
            &[
                Command::Output(OutputCommand::Select("alsa_input.pci".into())),
                Command::MasterGain(12.0),
            ],
        );
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("nothing after it"),
            "{:?}",
            outcome.stderr
        );
        assert_eq!(a.state.master_gain_db, before);

        // Alone on its line, the refusal says nothing about a rest.
        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Select("Jabra".into()))],
        );
        assert!(!outcome.stderr.contains("nothing after it"));

        // A line whose device is found goes on as before.
        let outcome = run(
            &mut a,
            &[
                Command::Output(OutputCommand::Select("alsa_output.pci".into())),
                Command::MasterGain(-6.0),
            ],
        );
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.state.master_gain_db, -6.0);
    }

    #[test]
    fn off_detaches_each_lane_and_leaves_the_other_alone() {
        let mut a = app();
        a.state.devices = mixed_devices();
        run(
            &mut a,
            &[
                Command::Output(OutputCommand::Select("alsa_output.pci".into())),
                Command::Input(InputCommand::Select("alsa_input.pci".into())),
            ],
        );
        assert_eq!(
            (a.state.selected_output, a.state.selected_input),
            (Some(0), Some(3))
        );

        run(&mut a, &[Command::Output(OutputCommand::Detach)]);
        assert_eq!(
            (a.state.selected_output, a.state.selected_input),
            (None, Some(3))
        );
        assert!(!a.settings().lane_enabled(DeviceDirection::Output));
        assert!(a.settings().lane_enabled(DeviceDirection::Input));

        run(&mut a, &[Command::Input(InputCommand::Detach)]);
        assert_eq!(
            (a.state.selected_output, a.state.selected_input),
            (None, None)
        );
        assert!(!a.settings().lane_enabled(DeviceDirection::Input));
    }

    #[test]
    fn next_output_cycles_the_outputs_and_next_input_the_inputs() {
        let mut a = app();
        a.state.devices = mixed_devices();

        // Nothing selected: the first *output*, never an input.
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(a.state.selected_output, Some(0));
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(a.state.selected_output, Some(1));
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(
            a.state.selected_output,
            Some(0),
            "wraps among the outputs, skipping the inputs"
        );
        assert_eq!(
            a.state.selected_input, None,
            "--next-output never touches the microphone"
        );

        // The input lane has a keybind of its own, whatever the window is editing.
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(a.state.selected_input, Some(2));
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(a.state.selected_input, Some(3));
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(
            a.state.selected_input,
            Some(2),
            "wraps among the inputs, never back to a sink"
        );
        assert_eq!(
            a.state.selected_output,
            Some(0),
            "--next-input never touches the speakers"
        );

        // And --next-output while the microphone is being edited still cycles the speakers.
        assert_eq!(a.state.direction, DeviceDirection::Input);
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(a.state.selected_output, Some(1));
        assert_eq!(a.state.selected_input, Some(2));
    }

    #[test]
    fn next_input_steps_over_a_virtual_cable() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.state.devices[2].is_virtual = true;
        for _ in 0..2 {
            run(&mut a, &[Command::Input(InputCommand::Next)]);
            assert_eq!(a.state.selected_input, Some(3));
        }
    }

    #[test]
    fn next_output_and_next_input_walk_their_priority_lists_in_order() {
        use crossfx_core::messages::AudioToUi;
        use crossfx_ui::dialogs::settings::SettingsAction;
        let mut a = app();
        // The first list ranks each direction as the engine names it; Settings then puts the
        // fifine output and the Ryzen microphone first.
        a.receive(AudioToUi::Devices(mixed_devices()));
        let mut pane = a.settings_state();
        a.handle_settings(&SettingsAction::MoveDeviceUp(1), &mut pane);
        a.handle_settings(&SettingsAction::MoveMicrophoneUp(1), &mut pane);
        let names: Vec<&str> = a.state.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "alsa_output.usb-fifine",
                "alsa_output.pci",
                "alsa_input.pci",
                "alsa_input.usb-fifine"
            ]
        );
        let output = |a: &App| {
            a.state
                .device_for(DeviceDirection::Output)
                .map(|d| d.name.clone())
        };
        let input = |a: &App| {
            a.state
                .device_for(DeviceDirection::Input)
                .map(|d| d.name.clone())
        };

        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(
            output(&a).as_deref(),
            Some("alsa_output.usb-fifine"),
            "the top of the list"
        );
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(output(&a).as_deref(), Some("alsa_output.pci"));
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(input(&a).as_deref(), Some("alsa_input.pci"));
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(input(&a).as_deref(), Some("alsa_input.usb-fifine"));
    }

    #[test]
    fn a_lone_device_is_a_no_op_for_next_but_a_detached_lane_comes_back_on_it() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.state.devices.truncate(3); // two outputs, one input
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(
            a.state.selected_input,
            Some(2),
            "off → the one microphone there is"
        );
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(a.state.selected_input, Some(2), "nowhere else to go");

        // No device of that direction at all: nothing to do, and nothing to fail.
        a.state.devices.truncate(2);
        a.state.selected_input = None;
        let outcome = run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert!(!outcome.failed);
        assert_eq!(a.state.selected_input, None);
    }

    /// Review C, e27-1: a `--next-input` with nowhere to move still makes the microphone the
    /// lane the line edits, so the gain after it does not land on the speakers.
    #[test]
    fn a_next_that_cannot_move_still_points_the_line_at_its_lane() {
        let mut a = app();
        a.state.devices = mixed_devices();
        a.state.devices.truncate(3); // two outputs, one input
        run(&mut a, &[Command::Input(InputCommand::Next)]);
        assert_eq!(a.state.selected_input, Some(2));
        a.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        let speakers = a.state.master_gain_db;

        let outcome = run(
            &mut a,
            &[Command::Input(InputCommand::Next), Command::MasterGain(7.0)],
        );
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.state.selected_input, Some(2), "nowhere else to go");
        assert_eq!(a.state.direction, DeviceDirection::Input);
        assert_eq!(a.state.master_gain_db, 7.0, "the microphone's gain");
        a.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(a.state.master_gain_db, speakers, "the speakers' gain moved");
    }

    #[test]
    fn status_reports_each_lane_under_its_own_name() {
        let mut a = app();
        a.state.devices = mixed_devices();
        let lines = status_lines(&mut a);
        assert_eq!(line(&lines, "output"), "(none)");
        assert_eq!(line(&lines, "input"), "(none)");
        assert_eq!(line(&lines, "direction"), "output");

        run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_input.pci".into(),
            ))],
        );
        let lines = status_lines(&mut a);
        assert_eq!(
            line(&lines, "output"),
            "(none)",
            "the speakers are still detached"
        );
        assert_eq!(
            line(&lines, "input"),
            "Ryzen HD Audio Controller Analogue Stereo"
        );
        assert_eq!(line(&lines, "direction"), "input");
    }

    #[test]
    fn edit_switches_the_lane_the_window_and_the_preset_commands_address() {
        let mut a = app_with_presets("edit");
        assert_eq!(a.state.direction, DeviceDirection::Output);
        run(&mut a, &[Command::EditDirection(DeviceDirection::Input)]);
        assert_eq!(a.state.direction, DeviceDirection::Input);
        assert_eq!(a.settings().device_direction, DeviceDirection::Input);
        let names: Vec<&str> = a.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Clean Voice", "Flat Voice"]);

        run(&mut a, &[Command::EditDirection(DeviceDirection::Output)]);
        assert_eq!(a.state.direction, DeviceDirection::Output);
    }

    #[test]
    fn an_unknown_preset_name_fails_in_either_lane() {
        let mut a = app_with_presets("unknown-preset");
        for lane in DeviceDirection::ALL {
            run(&mut a, &[Command::EditDirection(lane)]);
            let before = a.state.selected_preset;
            let outcome = run(
                &mut a,
                &[Command::Preset(PresetCommand::Select("Nope".into()))],
            );
            assert!(outcome.failed, "{lane:?}: exited zero having done nothing");
            assert!(
                outcome
                    .stderr
                    .contains(&format!("no {} preset is called \"Nope\"", lane.key())),
                "{:?}",
                outcome.stderr
            );
            assert_eq!(
                a.state.selected_preset, before,
                "{lane:?}: the selection moved"
            );
        }
    }

    #[test]
    fn a_preset_of_the_other_lane_fails_and_says_how_to_reach_it() {
        let mut a = app_with_presets("other-lane");
        let outcome = run(
            &mut a,
            &[Command::Preset(PresetCommand::Select("Flat Voice".into()))],
        );
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("--edit=input"),
            "{:?}",
            outcome.stderr
        );
        assert_eq!(
            a.state.direction,
            DeviceDirection::Output,
            "not switched behind the user's back"
        );

        // With the lane named, the same name works.
        let outcome = run(
            &mut a,
            &[
                Command::EditDirection(DeviceDirection::Input),
                Command::Preset(PresetCommand::Select("Flat Voice".into())),
            ],
        );
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(
            a.state.preset().map(|p| p.name.as_str()),
            Some("Flat Voice")
        );
        assert_eq!(a.settings().input_preset, "Flat Voice");
    }

    #[test]
    fn a_known_preset_is_selected_in_the_edit_direction() {
        let mut a = app_with_presets("known-preset");
        let outcome = run(
            &mut a,
            &[Command::Preset(PresetCommand::Select("Beta".into()))],
        );
        assert!(!outcome.failed && outcome.stderr.is_empty(), "{outcome:?}");
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert_eq!(a.settings().output_preset, "Beta");
    }

    #[test]
    fn a_line_with_a_device_and_a_preset_puts_the_preset_on_that_device_lane() {
        // `crossfx --input=… --preset='Gaming Headset'`, the man page's own example: the device
        // runs first, so the preset is looked up in the microphone's list.
        let mut a = app_with_presets("device-then-preset");
        a.state.devices = mixed_devices();
        let cli = crate::cli::Cli::try_parse_from([
            "crossfx",
            "--preset=Flat Voice",
            "--input=alsa_input.pci",
        ])
        .expect("parses");
        let outcome = run(&mut a, &cli.commands());
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.state.direction, DeviceDirection::Input);
        assert_eq!(
            a.state.preset().map(|p| p.name.as_str()),
            Some("Flat Voice")
        );
    }

    /// Parse a command line and run it, as a cold start or a forwarded one would.
    fn run_line(a: &mut App, args: &[&str]) -> Outcome {
        let cli =
            crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args.iter().copied()))
                .expect("parses");
        run(a, &cli.commands())
    }

    /// The device list arriving, as far as a held `--output` or `--input` can tell.
    fn devices_arrive(a: &mut App) {
        a.state.devices = mixed_devices();
        a.mark_devices_seen_for_tests();
        a.apply_pending_device();
    }

    #[test]
    fn a_device_and_a_preset_at_login_find_the_preset_in_that_lane_before_the_list_arrives() {
        // The man page's example again, at login: the control socket answers before PipeWire has
        // listed anything, so the device is held. The preset still has to be looked up in the
        // microphone's list rather than refused as "no output preset", and still be the one the
        // microphone has once the list arrives.
        let mut a = app_with_presets("held-device-then-preset");
        assert!(!a.has_seen_devices());
        assert_eq!(a.state.direction, DeviceDirection::Output);

        let outcome = run_line(&mut a, &["--preset=Flat Voice", "--input=alsa_input.pci"]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert!(outcome.stderr.is_empty(), "{:?}", outcome.stderr);
        assert_eq!(a.state.direction, DeviceDirection::Input);
        assert_eq!(
            a.pending_device(DeviceDirection::Input),
            Some("alsa_input.pci")
        );
        assert_eq!(
            a.state.preset().map(|p| p.name.as_str()),
            Some("Flat Voice")
        );

        devices_arrive(&mut a);
        assert_eq!(a.state.selected_input, Some(3));
        assert_eq!(a.pending_device(DeviceDirection::Input), None);
        assert_eq!(a.state.direction, DeviceDirection::Input);
        assert_eq!(
            a.lane_preset(DeviceDirection::Input),
            Some(("Flat Voice", false))
        );
        assert_eq!(a.settings().input_preset, "Flat Voice");
    }

    #[test]
    fn a_voice_preset_picked_while_the_microphone_waits_is_the_one_it_remembers() {
        // What a held `--output` does with the `--preset` beside it, a held `--input` does too:
        // once the list arrives the microphone keeps the voice preset and remembers it, under
        // its own lane, for the next time it is picked.
        use crossfx_core::DeviceDirection::{Input, Output};
        let mut a = app_with_presets("held-microphone-remembers");
        let outcome = run_line(&mut a, &["--input=alsa_input.pci", "--preset=Flat Voice"]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(
            a.settings().preset_for_device("alsa_input.pci", Input),
            None,
            "nothing to remember it against yet"
        );

        devices_arrive(&mut a);
        assert_eq!(a.lane_preset(Input), Some(("Flat Voice", false)));
        assert_eq!(
            a.settings().preset_for_device("alsa_input.pci", Input),
            Some("Flat Voice")
        );
        assert_eq!(
            a.settings().preset_for_device("alsa_input.pci", Output),
            None
        );
    }

    #[test]
    fn a_preset_picked_while_the_device_waits_beats_the_one_the_device_remembers() {
        use crossfx_core::DeviceDirection::Output;
        let mut a = app_with_presets("held-preset-beats-remembered");

        // A session in which the speakers were used with Alpha, which they now remember.
        a.state.devices = mixed_devices();
        let outcome = run_line(&mut a, &["--output=alsa_output.pci", "--preset=Alpha"]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(
            a.settings().preset_for_device("alsa_output.pci", Output),
            Some("Alpha")
        );

        // The next login, before the list: the same speakers, with Beta this time.
        a.state.devices.clear();
        a.state.set_selection(Output, None);
        let outcome = run_line(&mut a, &["--output=alsa_output.pci", "--preset=Beta"]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.pending_device(Output), Some("alsa_output.pci"));
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Beta"));

        // Selecting the speakers would bring Alpha back. Beta was asked for after them.
        devices_arrive(&mut a);
        assert_eq!(a.state.selected_output, Some(0));
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert_eq!(a.settings().output_preset, "Beta");
        assert_eq!(
            a.settings().preset_for_device("alsa_output.pci", Output),
            Some("Beta"),
            "picked with the speakers on the line, so the speakers remember it"
        );
    }

    #[test]
    fn a_waiting_device_with_no_preset_picked_still_brings_back_its_own() {
        use crossfx_core::DeviceDirection::Output;
        let mut a = app_with_presets("held-device-remembered-preset");
        a.state.devices = mixed_devices();
        run_line(&mut a, &["--output=alsa_output.pci", "--preset=Beta"]);
        run_line(
            &mut a,
            &["--output=alsa_output.usb-fifine", "--preset=Alpha"],
        );
        a.state.devices.clear();
        a.state.set_selection(Output, None);

        let outcome = run_line(&mut a, &["--output=alsa_output.pci"]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        devices_arrive(&mut a);
        assert_eq!(a.state.selected_output, Some(0));
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Beta"));
    }

    #[test]
    fn edit_later_on_the_line_outlives_the_arrival_of_a_waiting_device() {
        // `--input=… --edit=output --preset=Beta` at login does what it does with the list there:
        // the microphone is selected, and the window, the preset and the settings stay on the
        // speakers, which `--edit` asked for after the microphone.
        let mut a = app_with_presets("held-device-then-edit");
        let outcome = run_line(
            &mut a,
            &["--input=alsa_input.pci", "--edit=output", "--preset=Beta"],
        );
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.state.direction, DeviceDirection::Output);

        devices_arrive(&mut a);
        assert_eq!(a.state.selected_input, Some(3));
        assert_eq!(a.state.direction, DeviceDirection::Output);
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert_eq!(a.settings().device_direction, DeviceDirection::Output);
    }

    #[test]
    fn two_waiting_devices_leave_the_edit_direction_on_the_later_one() {
        let mut a = app_with_presets("two-held-devices");
        run_line(
            &mut a,
            &["--output=alsa_output.pci", "--input=alsa_input.pci"],
        );
        devices_arrive(&mut a);
        assert_eq!(
            (a.state.selected_output, a.state.selected_input),
            (Some(0), Some(3))
        );
        assert_eq!(a.state.direction, DeviceDirection::Input);
    }

    #[test]
    fn off_before_the_list_arrives_cancels_the_device_the_lane_was_waiting_for() {
        use crossfx_core::DeviceDirection::{Input, Output};
        let mut a = app();
        a.select_device_when_listed("alsa_output.pci", Output);
        a.select_device_when_listed("alsa_input.pci", Input);

        let outcome = run(&mut a, &[Command::Output(OutputCommand::Detach)]);
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.pending_device(Output), None);
        assert_eq!(
            a.pending_device(Input),
            Some("alsa_input.pci"),
            "the other lane's wait is its own"
        );

        devices_arrive(&mut a);
        assert_eq!(
            a.state.selected_output, None,
            "`off` came after the name and was undone by the list"
        );
        assert!(!a.settings().lane_enabled(Output));
        assert_eq!(a.state.selected_input, Some(3));
    }

    #[test]
    fn a_listed_device_or_next_supersedes_a_device_still_waiting_for_the_list() {
        use crossfx_core::DeviceDirection::Output;

        // A name that resolves now settles the lane, and the held one is spent.
        let mut a = app();
        a.select_device_when_listed("alsa_output.usb-fifine", Output);
        a.state.devices = mixed_devices();
        let outcome = run(
            &mut a,
            &[Command::Output(OutputCommand::Select(
                "alsa_output.pci".into(),
            ))],
        );
        assert!(!outcome.failed, "{:?}", outcome.stderr);
        assert_eq!(a.pending_device(Output), None);
        devices_arrive(&mut a);
        assert_eq!(a.state.selected_output, Some(0));

        // `--next-output` says the held name is not the one wanted either, even with nowhere to
        // move to yet.
        let mut a = app();
        a.select_device_when_listed("alsa_output.usb-fifine", Output);
        run(&mut a, &[Command::Output(OutputCommand::Next)]);
        assert_eq!(a.pending_device(Output), None);
        devices_arrive(&mut a);
        assert_eq!(a.state.selected_output, None);
    }

    #[test]
    fn a_second_name_for_a_waiting_lane_replaces_the_first_and_the_preset_held_with_it() {
        use crossfx_core::DeviceDirection::Output;
        let mut a = app_with_presets("held-device-replaced");
        a.state.devices = mixed_devices();
        run_line(&mut a, &["--output=alsa_output.pci", "--preset=Alpha"]);
        a.state.devices.clear();
        a.state.set_selection(Output, None);

        // Beta was picked for the USB speakers; the line after it names other ones, which bring
        // back their own preset exactly as they would with the list there.
        run_line(
            &mut a,
            &["--output=alsa_output.usb-fifine", "--preset=Beta"],
        );
        run_line(&mut a, &["--output=alsa_output.pci"]);
        assert_eq!(a.pending_device(Output), Some("alsa_output.pci"));
        devices_arrive(&mut a);
        assert_eq!(a.state.selected_output, Some(0));
        assert_eq!(a.state.preset().map(|p| p.name.as_str()), Some("Alpha"));
    }

    #[test]
    fn noise_suppression_is_saved_and_reaches_the_voice_chain_from_either_lane() {
        let mut a = app_with_presets("noise-suppression");
        assert_eq!(a.state.direction, DeviceDirection::Output);
        run(
            &mut a,
            &[Command::NoiseSuppression(NoiseSuppressionOverride::Strong)],
        );
        assert_eq!(
            a.settings().noise_suppression,
            NoiseSuppressionOverride::Strong
        );
        assert!(a.input_params().rnnoise, "a pinned level runs the denoiser");
        assert_eq!(a.input_params().denoise_level, DenoiseLevel::Strong);
        assert_eq!(
            a.state.denoise_level,
            DenoiseLevel::Strong,
            "the strip says so too"
        );

        run(
            &mut a,
            &[Command::NoiseSuppression(NoiseSuppressionOverride::Off)],
        );
        assert!(!a.input_params().rnnoise);

        run(
            &mut a,
            &[Command::NoiseSuppression(NoiseSuppressionOverride::Preset)],
        );
        assert_eq!(
            a.settings().noise_suppression,
            NoiseSuppressionOverride::Preset
        );
    }

    #[test]
    fn an_open_settings_pane_follows_a_noise_suppression_set_from_the_command_line() {
        let mut a = app();
        let mut pane = a.settings_state();
        run(
            &mut a,
            &[Command::NoiseSuppression(NoiseSuppressionOverride::Light)],
        );
        a.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.settings.noise_suppression,
            NoiseSuppressionOverride::Light
        );
    }

    #[test]
    fn watch_is_refused_by_the_command_path_rather_than_answered_once() {
        let mut a = app();
        let outcome = run(
            &mut a,
            &[Command::Watch {
                json: true,
                meters: false,
            }],
        );
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("watch request"),
            "{}",
            outcome.stderr
        );
        assert!(outcome.stdout.is_empty());
        assert!(outcome.window.is_empty());
    }

    // The self-test is run against a scratch prefix, never through `run`: the command arm checks
    // this host's own installation, and with it the live PipeWire socket and session bus.

    #[test]
    fn a_self_test_handed_to_a_running_instance_answers_with_the_report() {
        let (_tmp, env) = crate::selftest::tests::installed();
        let outcome = self_test_outcome(&env, true);
        let report: Value = serde_json::from_str(&outcome.stdout).expect("the report is JSON");
        assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(report["ok"].as_bool(), Some(true), "{}", outcome.stdout);
        assert!(!outcome.failed, "a passing installation exits zero");
        assert!(outcome.stderr.is_empty());
        assert!(
            outcome.window.is_empty(),
            "a self-test never raises the window"
        );
    }

    #[test]
    fn a_self_test_that_finds_a_broken_installation_fails_the_command() {
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let env = crate::selftest::Environment::for_prefix(tmp.path());
        let outcome = self_test_outcome(&env, true);
        let report: Value = serde_json::from_str(&outcome.stdout).expect("the report is JSON");
        assert_eq!(
            report["ok"].as_bool(),
            Some(false),
            "an empty prefix has no presets"
        );
        assert!(
            outcome.failed,
            "a failing check makes the invoking process exit non-zero"
        );
        assert!(outcome.window.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_self_test_without_json_answers_one_line_per_check() {
        let (_tmp, env) = crate::selftest::tests::installed();
        let outcome = self_test_outcome(&env, false);
        assert!(serde_json::from_str::<Value>(&outcome.stdout).is_err());
        let first = outcome.stdout.lines().next().expect("a line");
        assert!(first.starts_with("version: ok"), "{first}");
        assert!(
            outcome
                .stdout
                .lines()
                .any(|line| line.starts_with("pipewire: skip")),
            "the scratch prefix has no PipeWire, so nothing is probed: {}",
            outcome.stdout
        );
    }

    /// `output.calibration` and the `calibration:` line (design §5.6): the profile's name, whether
    /// it runs and why not, its preamp at the lane's rate, and whether the channels were checked.
    #[test]
    fn the_status_says_what_the_output_calibration_does_and_why_a_profile_rests() {
        use crossfx_core::calibration::{OutputCalibration, Playing};
        let mut entry = OutputCalibration::new("dev", "");
        entry.profile = "Some Headphones".to_owned();
        entry.profile_on = true;
        entry.filters = vec!["PK 1000 4 1".to_owned()];
        entry.speakers_on = true;
        entry.swap_front = true;
        let table = [entry];
        let playing = Playing {
            entry: Some(0),
            profile: true,
            speakers: true,
            ..Playing::default()
        };
        let status = CalibrationStatus::of(playing, &table, true, false, 48_000);
        assert!(status.saved && status.profile_active && status.speakers_active);
        assert_eq!(status.profile.as_deref(), Some("Some Headphones"));
        assert!(status.preamp_db.is_some_and(|preamp| preamp <= -3.9));
        assert_eq!(status.line(), "Some Headphones, channels checked");
        for (power, original, rate, reason) in [
            (false, false, 48_000, "power_off"),
            (true, true, 48_000, "original_sound"),
            (true, false, 22_050, "low_rate"),
        ] {
            let status = CalibrationStatus::of(playing, &table, power, original, rate);
            assert_eq!(status.reason, Some(reason));
            assert!(!status.profile_active);
            let parts = !original && (power || !POWER_ENDS_THE_LANE);
            assert_eq!(status.speakers_active, parts, "{reason}");
        }
        let none = CalibrationStatus::of(Playing::default(), &table, true, false, 48_000);
        assert!(!none.saved);
        assert_eq!(none.line(), "none");
        let resting = CalibrationStatus::of(playing, &table, true, false, 22_050);
        let json = serde_json::to_value(&resting).expect("JSON");
        assert_eq!(json["reason"], "low_rate");
        assert_eq!(
            resting.line(),
            "Some Headphones (resting: low_rate), channels checked"
        );
    }

    #[test]
    fn the_status_reports_delays_and_room_cuts_and_they_rest_with_the_original_sound() {
        use crossfx_core::calibration::{OutputCalibration, Playing};
        let mut entry = OutputCalibration::new("dev", "");
        entry.timing_on = true;
        entry.delays_ms.insert("FL".to_owned(), 3.0);
        entry.delays_ms.insert("FR".to_owned(), 1.0);
        entry.room_on = true;
        entry.room_cuts.push("PK 63 -6 4".to_owned());
        let table = [entry];
        let playing = Playing {
            entry: Some(0),
            timing: true,
            room: true,
            added_latency_ms: 2.0,
            ..Playing::default()
        };
        // Without a layout every named position counts, so the missing ones sit at 0 and the
        // entry's own values are already normalised.
        let status = CalibrationStatus::of(playing, &table, true, false, 48_000);
        assert!(status.timing_active && status.room_active);
        assert_eq!(status.room_cuts, 1);
        assert!((status.added_latency_ms - 2.0).abs() < 1e-6);
        assert_eq!(status.delays.get("FL"), Some(&3.0));
        assert_eq!(status.delays.get("FR"), Some(&1.0));
        // With the lane's stereo layout, delays are reported as the lane applies them:
        // min-subtracted, zero omitted.
        let stereo = crossfx_core::calibration::Layout::new(&[
            Some(crossfx_core::calibration::Position::FrontLeft),
            Some(crossfx_core::calibration::Position::FrontRight),
        ]);
        let status = CalibrationStatus::of(
            Playing {
                layout: stereo,
                ..playing
            },
            &table,
            true,
            false,
            48_000,
        );
        assert_eq!(status.delays.get("FL"), Some(&2.0));
        assert_eq!(status.delays.get("FR"), None);
        let json = serde_json::to_value(&status).expect("JSON");
        assert_eq!(json["timing_active"], true);
        assert_eq!(json["room_cuts"], 1);
        assert_eq!(json["delays"]["FL"], 2.0);
        assert!(json["delays"].get("FR").is_none());
        assert_eq!(status.line(), "delays +2.00 ms, room 1 cuts");
        // «Like the original FxSound LLC» with sound switches calibration off.
        let original = CalibrationStatus::of(playing, &table, true, true, 48_000);
        assert!(!original.timing_active && !original.room_active);
        assert_eq!(original.room_cuts, 0);
        assert!(original.delays.is_empty());
        assert_eq!(original.line(), "none");
        // The power off: on Windows it ends the lane, and the parts with it, and says so.
        let powered_off = CalibrationStatus::of(playing, &table, false, false, 48_000);
        assert!(powered_off.saved);
        assert_eq!(powered_off.timing_active, !POWER_ENDS_THE_LANE);
        assert_eq!(powered_off.room_active, !POWER_ENDS_THE_LANE);
        assert_eq!(powered_off.delays.is_empty(), POWER_ENDS_THE_LANE);
        assert_eq!(
            powered_off.reason,
            POWER_ENDS_THE_LANE.then_some("power_off")
        );
        // A saved entry whose parts are off plays nothing and reports nothing.
        let off = CalibrationStatus::of(
            Playing {
                entry: Some(0),
                ..Playing::default()
            },
            &table,
            true,
            false,
            48_000,
        );
        assert!(!off.timing_active && !off.room_active);
        let json = serde_json::to_value(&off).expect("JSON");
        assert!(json.get("delays").is_none(), "empty delays are left out");
        // A preview is unsaved and its entry is not in the table: active flags never claim
        // data that is not there, and the measurement availability is reported separately.
        let preview = CalibrationStatus::of(
            Playing {
                preview: true,
                profile: true,
                speakers: true,
                timing: true,
                room: true,
                ..Playing::default()
            },
            &table,
            true,
            false,
            48_000,
        );
        assert!(!preview.saved);
        // The hearing check and the response: that they play, and none of their numbers.
        let both = Playing {
            entry: Some(0),
            hearing: true,
            response: true,
            ..Playing::default()
        };
        let status_of =
            |playing, power| CalibrationStatus::of(playing, &table, power, false, 48_000);
        let sides = status_of(both, true);
        assert!(sides.hearing_active && sides.response_active);
        assert_eq!(sides.line(), "hearing check, full range corrected");
        let json = serde_json::to_value(&sides).expect("JSON");
        assert_eq!(json["hearing_active"], true);
        let rests = status_of(both, false);
        assert!(!rests.hearing_active);
        assert_eq!(rests.response_active, !POWER_ENDS_THE_LANE);
        // The hearing check alone: the power rests it on both systems, and the reason says so
        // (N10-3).
        let hearing = Playing {
            response: false,
            ..both
        };
        assert_eq!(status_of(hearing, false).reason, Some("power_off"));
        assert_eq!(status_of(hearing, true).reason, None);
        let original = CalibrationStatus::of(hearing, &table, false, true, 48_000);
        assert_eq!(original.reason, None);
        let previewed = Playing {
            preview: true,
            ..hearing
        };
        assert_eq!(status_of(previewed, false).reason, None);
        let unsaved = Playing {
            entry: None,
            preview: true,
            ..both
        };
        assert!(!status_of(unsaved, true).hearing_active);
        // The tuning by ear likewise; and the original's sound and an older effect say so.
        let tuned = Playing {
            entry: Some(0),
            tuning: true,
            ..Playing::default()
        };
        let plays = status_of(tuned, true);
        assert!(plays.tuning_active && !plays.hearing_active);
        assert_eq!(
            (plays.reason, plays.line().as_str()),
            (None, "tuned by ear")
        );
        let rests = status_of(tuned, false);
        assert!(!rests.tuning_active);
        assert_eq!(rests.reason, Some("power_off"));
        let original = CalibrationStatus::of(tuned, &table, true, true, 48_000);
        assert!(!original.tuning_active);
        assert_eq!(original.reason, Some("original_sound"));
        // A headset's 16 kHz rests it too; the power and the original's sound come first, a
        // profile has its own word, and a rate nobody knows yet is not a low one.
        let at = |power, original, rate| {
            let status = CalibrationStatus::of(tuned, &table, power, original, rate);
            (status.tuning_active, status.reason)
        };
        assert_eq!(at(true, false, 16_000), (false, Some("low_rate")));
        assert_eq!(at(false, false, 16_000), (false, Some("power_off")));
        assert_eq!(at(true, true, 16_000), (false, Some("original_sound")));
        for rate in [0, 32_000, 48_000] {
            assert_eq!(at(true, false, rate), (true, None), "{rate}");
        }
        let previewed = Playing {
            preview: true,
            ..tuned
        };
        let previewed = CalibrationStatus::of(previewed, &table, true, false, 16_000);
        assert_eq!(previewed.reason, None);
        let mut by_ear = table.clone();
        by_ear[0].sweep_on = true;
        by_ear[0].sweep_filters = vec!["PK 6213 -3.25 5".to_owned()];
        // An effect of 1.3.4 plays the rest, so the engine reports no tuning.
        let old = Playing {
            tuning: false,
            speakers: true,
            ..tuned
        };
        let of = |outdated, table: &[_]| {
            CalibrationStatus::of(old, table, true, false, 48_000)
                .with_tuning_outdated(outdated, old, table)
        };
        assert_eq!(of(true, &by_ear).reason, Some("effect_outdated"));
        assert!(of(true, &by_ear).speakers_active);
        assert_eq!(of(false, &by_ear).reason, None);
        assert_eq!(of(true, &table).reason, None, "nothing is missing");
        let printed = format!(
            "{} {}",
            serde_json::to_string(&of(true, &by_ear)).expect("JSON"),
            of(true, &by_ear).line()
        );
        for personal in ["6213", "3.25", "sweep", "tone"] {
            assert!(!printed.contains(personal), "{printed}");
        }
        assert!(!preview.timing_active && !preview.room_active && !preview.speakers_active);
        assert!(!preview.profile_active);
        assert!(preview.delays.is_empty() && preview.room_cuts == 0);
        let json = serde_json::to_value(&preview).expect("JSON");
        assert_eq!(json["measurement"]["available"], true);
        assert!(json["measurement"]["reason"].is_null());
        let facts = crossfx_core::calibration::MeasureAvailability {
            separate_speakers: true,
            sound_mode_supported: true,
            mic: Some(crossfx_core::calibration::MeasureMicFacts {
                bluetooth: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let unavailable = status.with_measurement(&facts);
        assert!(!unavailable.measurement.available);
        assert_eq!(unavailable.measurement.reason, Some("bluetooth_mic"));
        // Windows still runs an older effect: nothing of the calibration plays, and why.
        let outdated = CalibrationStatus::of(
            Playing {
                entry: Some(0),
                ..Playing::default()
            },
            &table,
            true,
            false,
            48_000,
        )
        .with_measurement(&crossfx_core::calibration::MeasureAvailability {
            effect_outdated: true,
            ..facts.clone()
        });
        assert!(outdated.saved && !outdated.profile_active && !outdated.speakers_active);
        assert_eq!(outdated.reason, Some("effect_outdated"));
        assert_eq!(outdated.measurement.reason, Some("effect_outdated"));
        // The original's sound besides: that is what keeps the calibration from playing.
        let outdated_original = CalibrationStatus::of(
            Playing {
                entry: Some(0),
                ..Playing::default()
            },
            &table,
            true,
            true,
            48_000,
        )
        .with_measurement(&crossfx_core::calibration::MeasureAvailability {
            effect_outdated: true,
            sound_mode_supported: false,
            ..facts.clone()
        });
        assert_eq!(outdated_original.reason, Some("original_sound"));
        assert_eq!(
            outdated_original.measurement.reason,
            Some("sound_mode_unsupported")
        );
        assert_eq!(
            unavailable.measurement.line(),
            "unavailable (bluetooth_mic)"
        );
    }

    /// Windows' twin of the two around it: a line per check, and the scratch prefix asks this
    /// machine's audio nothing.
    #[cfg(windows)]
    #[test]
    fn a_self_test_on_windows_answers_a_line_per_check_and_probes_no_audio_from_a_scratch_prefix() {
        let (_tmp, env) = crate::selftest::tests::installed();
        assert!(!env.probe_audio);
        let outcome = self_test_outcome(&env, false);
        let first = outcome.stdout.lines().next().expect("a line");
        assert!(first.starts_with("version: ok"), "{first}");
        // The driver's checks (W7) read the sound mode, which nothing probed here reads: they skip
        // too, and `third_party_notices` with them ("the installation was not read").
        for check in [
            "windows_audio: skip",
            "virtual_device: skip",
            "audio_mode: skip",
            "apo_registration: skip",
            "fxsound_driver: skip",
            "original_fxsound: skip",
            "third_party_notices: skip",
            "control_pipe: ok",
        ] {
            assert!(
                outcome.stdout.lines().any(|line| line.starts_with(check)),
                "no {check:?} in:\n{}",
                outcome.stdout
            );
        }
        let report: Value =
            serde_json::from_str(&self_test_outcome(&env, true).stdout).expect("JSON");
        // selftest's `on_windows_the_checks_come_in_a_fixed_order_with_stable_names` names all 21.
        assert_eq!(report["checks"].as_array().map(Vec::len), Some(21));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_scratch_prefix_the_command_tests_use_probes_neither_pipewire_nor_the_bus() {
        let (_tmp, env) = crate::selftest::tests::installed();
        assert_eq!(env.xdg_runtime_dir, None);
        assert_eq!(env.dbus_address, None);
        let outcome = self_test_outcome(&env, true);
        let report: Value = serde_json::from_str(&outcome.stdout).expect("the report is JSON");
        let status_of = |name: &str| {
            report["checks"]
                .as_array()
                .expect("checks")
                .iter()
                .find(|check| check["name"] == name)
                .map(|check| check["status"].clone())
        };
        assert_eq!(status_of("pipewire"), Some(Value::from("skip")));
        assert_eq!(status_of("dbus"), Some(Value::from("skip")));
    }

    #[test]
    fn an_unknown_output_name_changes_nothing() {
        let mut a = app();
        run(
            &mut a,
            &[Command::Output(OutputCommand::Select("nope".into()))],
        );
        assert!(a.state.selected_device().is_none());
    }

    #[test]
    fn the_view_command_only_switches_when_it_differs() {
        let mut a = app();
        assert_eq!(a.state.view, ViewMode::Pro);
        run(&mut a, &[Command::View(ViewMode::Pro)]);
        assert_eq!(
            a.state.view,
            ViewMode::Pro,
            "asking for the current view is a no-op"
        );
        run(&mut a, &[Command::View(ViewMode::Lite)]);
        assert_eq!(a.state.view, ViewMode::Lite);
    }

    #[test]
    fn the_level_commands_are_clamped_like_the_sliders() {
        let mut a = app();
        run(
            &mut a,
            &[
                Command::MasterGain(99.0),
                Command::Balance(-99.0),
                Command::FilterQ(9.0),
                Command::VolumeLeveling(9.0),
            ],
        );
        assert_eq!(a.state.master_gain_db, 20.0);
        assert_eq!(a.state.balance_db, -20.0);
        assert_eq!(a.state.filter_q, 3.0);
        assert_eq!(a.state.volume_leveling, 4.0);
    }

    #[test]
    fn several_commands_on_one_line_run_in_order() {
        let mut a = app();
        let outcome = run(
            &mut a,
            &[
                Command::Effects(vec![(Effect::Ambience, 3.0)]),
                Command::MasterGain(-6.0),
                Command::Status { json: false },
            ],
        );
        assert_eq!(a.state.effect(Effect::Ambience), 3.0);
        assert_eq!(a.state.master_gain_db, -6.0);
        // Status ran last, so it reports what the earlier commands did.
        assert!(outcome.stdout.contains("ambience: 3"));
        assert!(outcome.stdout.contains("master_gain: -6 dB"));
    }

    /// Where `lane` files a user preset called `name` under `user`, and where the other lane
    /// would have, had its kind of file been written for it.
    fn files(user: &std::path::Path, lane: DeviceDirection, name: &str) -> [std::path::PathBuf; 2] {
        let music = user.join(format!("{name}.fac"));
        let voice = user.join("Input").join(format!("{name}.toml"));
        match lane {
            DeviceDirection::Output => [music, voice],
            DeviceDirection::Input => [voice, music],
        }
    }

    fn preset(command: PresetCommand) -> Command {
        Command::Preset(command)
    }

    #[test]
    fn the_preset_commands_save_undo_rename_and_delete_in_either_lane() {
        // The hamburger's items from the command line: the same on the speakers' `.fac` set and
        // on the microphone's voice set, each lane's files in its own store and of its own kind.
        for lane in DeviceDirection::ALL {
            let tag = format!("preset-commands-{}", lane.key());
            let mut a = app_with_presets(&tag);
            let user = a.user_dir();
            run(&mut a, &[Command::EditDirection(lane)]);
            let first = a.state.presets[0].name.clone();
            run(&mut a, &[preset(PresetCommand::Select(first))]);
            run(&mut a, &[Command::BandGains(vec![(0, 6.0)])]);
            assert!(a.state.preset().is_some_and(|p| p.modified), "{lane:?}");

            let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Mine".into()))]);
            assert!(!outcome.failed, "{lane:?}: {}", outcome.stderr);
            let [own, other] = files(&user, lane, "Mine");
            assert!(own.is_file(), "{lane:?}: {}", own.display());
            assert!(!other.exists(), "{lane:?}: {}", other.display());
            assert_eq!(a.lane_preset(lane), Some(("Mine", false)), "{lane:?}");
            assert!(a.lane_has_preset(lane, "Mine"));
            assert!(!a.lane_has_preset(lane.other(), "Mine"));

            run(&mut a, &[Command::BandGains(vec![(0, -3.0)])]);
            assert_eq!(a.lane_preset(lane), Some(("Mine", true)), "{lane:?}");
            run(&mut a, &[preset(PresetCommand::Overwrite)]);
            assert_eq!(a.lane_preset(lane), Some(("Mine", false)), "{lane:?}");

            run(&mut a, &[Command::BandGains(vec![(0, 2.0)])]);
            run(&mut a, &[preset(PresetCommand::Undo)]);
            assert_eq!(a.lane_preset(lane), Some(("Mine", false)), "{lane:?}");
            assert_eq!(a.state.eq_bands[0].boost_db, -3.0, "{lane:?}: as saved");

            run(&mut a, &[preset(PresetCommand::Rename("Yours".into()))]);
            let [renamed, _] = files(&user, lane, "Yours");
            assert!(renamed.is_file(), "{lane:?}");
            assert!(!own.exists(), "{lane:?}");
            assert_eq!(a.lane_preset(lane), Some(("Yours", false)), "{lane:?}");

            run(&mut a, &[preset(PresetCommand::Delete)]);
            assert!(!renamed.exists(), "{lane:?}");
            assert!(!a.lane_has_preset(lane, "Yours"), "{lane:?}");
        }
    }

    #[test]
    fn a_user_voice_preset_is_selected_by_name_and_reported_with_its_changes() {
        let tag = "user-voice";
        let mut a = app_with_presets(tag);
        run(
            &mut a,
            &[
                Command::EditDirection(DeviceDirection::Input),
                preset(PresetCommand::Select("Flat Voice".into())),
                Command::BandGains(vec![(0, 6.0)]),
                preset(PresetCommand::SaveAs("Mine".into())),
                preset(PresetCommand::Select("Clean Voice".into())),
            ],
        );
        let outcome = run(&mut a, &[preset(PresetCommand::Select("Mine".into()))]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.settings().input_preset, "Mine");

        run(&mut a, &[Command::BandGains(vec![(1, 3.0)])]);
        let json = status(&mut a);
        assert_eq!(json["input"]["preset"], "Mine");
        assert_eq!(json["input"]["modified"], true, "{json}");
        assert_eq!(json["preset"], "Mine*");

        // From the speakers, the voice preset is the other lane's, and the refusal says so.
        run(&mut a, &[Command::EditDirection(DeviceDirection::Output)]);
        let outcome = run(&mut a, &[preset(PresetCommand::Select("Mine".into()))]);
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("--edit=input"),
            "{}",
            outcome.stderr
        );
    }

    #[test]
    fn num_bands_on_the_command_line_carries_the_curve_over() {
        // U1: `--num_bands` goes through the same remap as the window, rather than wiping the
        // curve flat — by frequency (audit report #13).
        let mut a = app();
        run(&mut a, &[Command::BandGains(vec![(0, 6.0), (9, -3.0)])]);
        let ten: Vec<f32> = a.state.eq_bands.iter().map(|b| b.boost_db).collect();
        run(&mut a, &[Command::NumBands(31)]);
        let gains: Vec<f32> = a.state.eq_bands.iter().map(|b| b.boost_db).collect();
        assert_eq!(gains, crossfx_dsp::eq::remap_band_gains(&ten, 31));
        assert!(
            (gains[5] - 6.0).abs() < 0.2,
            "the 62.5 Hz boost stays at 63 Hz: {gains:?}"
        );
        assert_eq!(gains[29], -3.0, "the 16 kHz cut stays at 16 kHz");
        assert_eq!(a.settings().num_bands, 31);
    }

    #[test]
    fn a_preset_command_the_menu_would_grey_out_is_refused_and_changes_nothing() {
        // U15: the same rule as the hamburger menu, with the reason on stderr and a non-zero exit
        // instead of a user copy shadowing a factory preset or a save nobody asked for.
        let tag = "refusals";
        let mut a = app_with_presets(tag);
        let user = a.user_dir();
        run(&mut a, &[preset(PresetCommand::Select("Alpha".into()))]);
        for (command, words) in [
            (PresetCommand::Overwrite, "factory"),
            (PresetCommand::Rename("Mine".into()), "factory"),
            (PresetCommand::Delete, "factory"),
            (PresetCommand::Undo, "no unsaved changes"),
        ] {
            let outcome = run(&mut a, &[preset(command.clone())]);
            assert!(outcome.failed, "{command:?}");
            assert!(
                outcome.stderr.contains(words),
                "{command:?}: {}",
                outcome.stderr
            );
        }

        run(&mut a, &[Command::BandGains(vec![(0, 6.0)])]);
        let outcome = run(&mut a, &[preset(PresetCommand::Overwrite)]);
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("--save_preset"),
            "{}",
            outcome.stderr
        );
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("beta".into()))]);
        assert!(outcome.failed);
        assert!(
            outcome.stderr.contains("already exists"),
            "{}",
            outcome.stderr
        );

        let saved: Vec<_> = std::fs::read_dir(&user)
            .map(|dir| {
                dir.filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "fac"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            saved,
            Vec::<std::path::PathBuf>::new(),
            "no user preset was written"
        );
        assert_eq!(
            a.lane_preset(DeviceDirection::Output),
            Some(("Alpha", true)),
            "the edits are still there to save under a new name"
        );
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Mine".into()))]);
        assert!(!outcome.failed, "{}", outcome.stderr);
    }

    #[test]
    fn save_preset_on_a_preset_with_no_unsaved_changes_saves_a_copy_of_it() {
        // 0.4.0 audit #17: `--save_preset=Copy` on a clean preset was refused, so copying a
        // factory preset meant moving a slider and moving it back first.
        let tag = "save-a-copy";
        let mut a = app_with_presets(tag);
        let user = a.user_dir();
        run(&mut a, &[preset(PresetCommand::Select("Alpha".into()))]);
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Copy".into()))]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert!(user.join("Copy.fac").is_file(), "the copy was written");
        assert_eq!(
            a.lane_preset(DeviceDirection::Output),
            Some(("Copy", false))
        );
        assert!(
            a.state
                .presets
                .iter()
                .any(|p| p.name == "Alpha" && p.factory),
            "the preset it copies is still there"
        );
    }

    #[test]
    fn a_line_stops_at_nothing_and_still_fails_for_the_command_that_was_refused() {
        // Each command is answered on its own: a refused one fails the line without undoing or
        // skipping the others, as an unknown device already does.
        let tag = "refusal-in-a-line";
        let mut a = app_with_presets(tag);
        let outcome = run(
            &mut a,
            &[
                preset(PresetCommand::Select("Alpha".into())),
                preset(PresetCommand::Delete),
                preset(PresetCommand::Select("Beta".into())),
            ],
        );
        assert!(outcome.failed);
        assert_eq!(outcome.stderr.lines().count(), 1, "{}", outcome.stderr);
        assert_eq!(
            a.lane_preset(DeviceDirection::Output),
            Some(("Beta", false))
        );
    }

    #[test]
    fn preset_commands_run_with_the_power_off_where_the_original_ignored_them() {
        // A deliberate difference (ARCHITECTURE.md): the original's menu greys its preset items
        // out while the power is off and its command line ignores them, but a script here is
        // answered, and the menu offers them too (0.4.0 audit R7).
        let tag = "power-off";
        let mut a = app_with_presets(tag);
        let outcome = run(
            &mut a,
            &[
                Command::Power(PowerCommand::Off),
                preset(PresetCommand::Select("Beta".into())),
                Command::BandGains(vec![(0, 6.0)]),
                preset(PresetCommand::SaveAs("Mine".into())),
            ],
        );
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert!(!a.state.power);
        assert_eq!(
            a.lane_preset(DeviceDirection::Output),
            Some(("Mine", false))
        );
        assert!(a.preset_menu().delete, "and the menu offers the same");
    }

    // ---- per-application presets --------------------------------------------------------------

    use crate::audio_link::FakeEngine;
    use crossfx_core::messages::AudioToUi;
    use crossfx_core::{AppKey, UiToAudio};

    const OUT: DeviceDirection = DeviceDirection::Output;
    const IN: DeviceDirection = DeviceDirection::Input;

    fn key(binary: &str, name: &str, flatpak: &str) -> AppKey {
        AppKey {
            binary: binary.to_owned(),
            name: name.to_owned(),
            flatpak: flatpak.to_owned(),
        }
    }

    fn battlefield() -> AppKey {
        key("bf6.exe", "Battlefield 6", "")
    }

    fn brave() -> AppKey {
        key("brave", "Brave", "")
    }

    fn discord() -> AppKey {
        key("Discord", "Discord", "com.discordapp.Discord")
    }

    fn stream(id: u32, direction: DeviceDirection, app: &AppKey) -> AppStream {
        AppStream {
            id,
            direction,
            app: app.clone(),
            route: None,
        }
    }

    fn on_route(id: u32, direction: DeviceDirection, app: &AppKey, preset: &str) -> AppStream {
        AppStream {
            route: Some(preset.to_owned()),
            ..stream(id, direction, app)
        }
    }

    /// An app started against a stand-in engine, both lanes on: the speakers' presets `Gaming`,
    /// `Music` and `Volume Boost`, the microphone's `Clean` and `Headset`. What start-up said and
    /// sent is taken already, and the store is kept in memory.
    fn with_apps() -> (App, FakeEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("scratch directory");
        let factory = dir.path().join("factory");
        std::fs::create_dir_all(&factory).expect("factory directory");
        for name in ["Gaming", "Music", "Volume Boost"] {
            let preset = crossfx_core::Preset {
                name: name.to_owned(),
                ..crossfx_core::Preset::default()
            };
            crossfx_preset::save(&preset, &factory.join(format!("{name}.fac"))).expect("write");
        }
        let mut music =
            crossfx_preset::PresetStore::with_dirs(vec![factory], dir.path().join("user"));
        music.rescan();
        let voice = |name: &str| crossfx_preset::input::InputPreset {
            name: name.to_owned(),
            ..crossfx_preset::input::InputPreset::default()
        };
        let voices = crate::app::voice_store_for_tests(
            &[voice("Clean"), voice("Headset")],
            &dir.path().join("voice-factory"),
            dir.path().join("user").join("Input"),
        );
        let mut settings = crossfx_core::Settings {
            output_preset: "Music".to_owned(),
            input_preset: "Clean".to_owned(),
            ..crossfx_core::Settings::default()
        };
        settings.set_lane_enabled(IN, true);
        let engine = FakeEngine::new();
        let mut app = App::start_for_tests(settings, music, voices, &engine);
        let _ = engine.take_sent();
        let _ = app.drain_events();
        (app, engine, dir)
    }

    /// The engine reports these streams, and the app takes the report.
    fn play(app: &mut App, engine: &FakeEngine, streams: Vec<AppStream>) {
        engine.feed(AudioToUi::AppStreams(streams));
        app.poll_audio();
    }

    /// The routes the controller last sent the engine since the last look, as (lane, application,
    /// preset); `None` when it sent none.
    fn routes_sent(engine: &FakeEngine) -> Option<Vec<(DeviceDirection, String, String)>> {
        engine
            .take_sent()
            .into_iter()
            .rev()
            .find_map(|message| match message {
                UiToAudio::SetAppRoutes(routes) => Some(
                    routes
                        .iter()
                        .map(|route| {
                            (
                                route.direction,
                                route.app.display().to_owned(),
                                route.preset.clone(),
                            )
                        })
                        .collect(),
                ),
                _ => None,
            })
    }

    /// What the rule for `app` says for `lane`, as the store has it.
    fn chosen(a: &App, app: &AppKey, lane: DeviceDirection) -> String {
        a.app_rules()
            .rule(app)
            .map(|rule| rule.preset(lane).to_owned())
            .unwrap_or_default()
    }

    fn triple(lane: DeviceDirection, app: &str, preset: &str) -> (DeviceDirection, String, String) {
        (lane, app.to_owned(), preset.to_owned())
    }

    #[test]
    fn app_preset_reaches_a_remembered_application_by_program_name_or_flatpak_id_in_any_case() {
        let (mut a, engine, _dir) = with_apps();
        play(
            &mut a,
            &engine,
            vec![
                stream(1, OUT, &battlefield()),
                stream(2, OUT, &brave()),
                stream(3, IN, &discord()),
            ],
        );
        let _ = engine.take_sent();
        let direction = a.state.direction;

        let mut args = vec![
            "--app-preset=BF6.EXE=Gaming",
            "--app-preset=brave=Volume Boost",
        ];
        if crossfx_core::PLATFORM.app_input_presets {
            args.push("--app-input-preset=COM.DISCORDAPP.DISCORD=Headset");
        }
        let outcome = run_line(&mut a, &args);
        assert!(
            !outcome.failed && outcome.stderr.is_empty(),
            "{}",
            outcome.stderr
        );
        assert!(outcome.window.is_empty(), "no window: {:?}", outcome.window);
        assert_eq!(a.state.direction, direction, "the edit direction stays");
        assert_eq!(a.app_rules().apps.len(), 3, "no rule was added");
        assert_eq!(chosen(&a, &battlefield(), OUT), "Gaming");
        assert_eq!(chosen(&a, &brave(), OUT), "Volume Boost");
        assert_eq!(
            chosen(&a, &discord(), IN),
            if crossfx_core::PLATFORM.app_input_presets {
                "Headset"
            } else {
                ""
            }
        );
        let mut routes = vec![
            triple(OUT, "Battlefield 6", "Gaming"),
            triple(OUT, "Brave", "Volume Boost"),
            // Discord's rule follows the speakers, and it could outrank the two above for a
            // stream that carried its id and their program or name.
            triple(OUT, "Discord", ""),
        ];
        if crossfx_core::PLATFORM.app_input_presets {
            routes.push(triple(IN, "Discord", "Headset"));
        }
        assert_eq!(
            routes_sent(&engine),
            Some(routes),
            "sent at once, the way the Settings pane's choice is"
        );

        // By the name the window shows, in another case.
        let outcome = run_line(&mut a, &["--app-preset=battlefield 6=Music"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(chosen(&a, &battlefield(), OUT), "Music");
        assert_eq!(a.app_rules().apps.len(), 3);
    }

    #[test]
    fn the_flatpak_id_decides_before_the_program_and_the_program_before_the_name() {
        let (mut a, engine, _dir) = with_apps();
        let vesktop = key("vesktop", "Discord", "");
        let canary = key("Discord", "Discord Canary", "com.discordapp.DiscordCanary");
        let spotify = key("", "Spotify", "");
        play(
            &mut a,
            &engine,
            vec![
                stream(1, IN, &vesktop),
                stream(2, IN, &canary),
                stream(3, OUT, &spotify),
            ],
        );

        // No Flatpak is called `discord`, and a program is: the one called `Discord Canary`.
        if crossfx_core::PLATFORM.app_input_presets {
            run_line(&mut a, &["--app-input-preset=discord=Headset"]);
        } else {
            a.set_named_app_preset("discord", IN, Some("Headset"))
                .expect("input rule");
        }
        assert_eq!(chosen(&a, &canary, IN), "Headset");
        assert_eq!(
            chosen(&a, &vesktop, IN),
            "",
            "its name is Discord, its program is not"
        );

        if crossfx_core::PLATFORM.app_input_presets {
            run_line(
                &mut a,
                &["--app-input-preset=com.discordapp.discordcanary=Clean"],
            );
        } else {
            a.set_named_app_preset("com.discordapp.discordcanary", IN, Some("Clean"))
                .expect("input rule");
        }
        assert_eq!(chosen(&a, &canary, IN), "Clean");
        if crossfx_core::PLATFORM.app_input_presets {
            run_line(&mut a, &["--app-input-preset=/usr/bin/VESKTOP=Headset"]);
        } else {
            a.set_named_app_preset("/usr/bin/VESKTOP", IN, Some("Headset"))
                .expect("input rule");
        }
        assert_eq!(
            chosen(&a, &vesktop, IN),
            "Headset",
            "by the program's last component"
        );
        run_line(&mut a, &["--app-preset=SPOTIFY=Music"]);
        assert_eq!(
            chosen(&a, &spotify, OUT),
            "Music",
            "by its name, when that is all it has"
        );
        assert_eq!(a.app_rules().apps.len(), 3);
    }

    #[test]
    fn a_name_two_remembered_applications_answer_to_gives_both_the_preset() {
        let (mut a, engine, _dir) = with_apps();
        let native = key("firefox", "Firefox", "");
        let sandboxed = key("firefox", "Firefox", "org.mozilla.firefox");
        play(&mut a, &engine, vec![stream(1, OUT, &native)]);
        a.set_app_preset(&sandboxed, IN, Some("Headset"))
            .expect("a rule of the sandboxed one's own");
        assert_eq!(a.app_rules().apps.len(), 2);

        run_line(&mut a, &["--app-preset=Firefox=Gaming"]);
        assert_eq!(chosen(&a, &native, OUT), "Gaming");
        assert_eq!(chosen(&a, &sandboxed, OUT), "Gaming");

        run_line(&mut a, &["--app-preset=org.mozilla.firefox=Music"]);
        assert_eq!(
            chosen(&a, &sandboxed, OUT),
            "Music",
            "the Flatpak id tells them apart"
        );
        assert_eq!(chosen(&a, &native, OUT), "Gaming");
    }

    #[test]
    fn a_running_application_a_rule_covers_under_other_names_is_still_reached_by_its_own() {
        let (mut a, engine, _dir) = with_apps();
        let native = key("firefox", "Firefox", "");
        let sandboxed = key("firefox", "Firefox", "org.mozilla.firefox");
        play(&mut a, &engine, vec![stream(1, OUT, &native)]);
        a.set_app_preset(&native, IN, Some("Clean"))
            .expect("chosen");
        // The Flatpak one plays now, and the native one's rule covers it: its id is in no rule.
        play(&mut a, &engine, vec![stream(2, OUT, &sandboxed)]);
        assert_eq!(a.app_rules().apps.len(), 1);
        let _ = engine.take_sent();

        let outcome = run_line(&mut a, &["--app-preset=org.mozilla.firefox=Gaming"]);
        assert!(
            outcome.stderr.is_empty(),
            "it is running: {}",
            outcome.stderr
        );
        assert_eq!(a.app_rules().apps.len(), 2, "a rule of its own");
        assert_eq!(chosen(&a, &sandboxed, OUT), "Gaming");
        assert_eq!(chosen(&a, &sandboxed, IN), "Clean", "carried over");
        assert_eq!(chosen(&a, &native, OUT), "", "the native one is untouched");
        assert!(routes_sent(&engine).is_some(), "sent at once");
        // The engine runs what the store says for each: the native rule follows the speakers
        // beside the Flatpak's on Gaming, which matches the native stream by its program too.
        let lane = |direction: DeviceDirection| -> Vec<&crossfx_core::messages::AppRoute> {
            a.app_routes()
                .iter()
                .filter(|route| route.direction == direction)
                .collect()
        };
        let engine_runs = |direction: DeviceDirection, app: &AppKey| {
            let lane = lane(direction);
            app.best_match(lane.iter().map(|route| &route.app))
                .map(|at| lane[at].preset.clone())
                .unwrap_or_default()
        };
        assert_eq!(engine_runs(OUT, &sandboxed), "Gaming");
        assert_eq!(engine_runs(OUT, &native), "");
        assert_eq!(engine_runs(IN, &sandboxed), "Clean");
        assert_eq!(engine_runs(IN, &native), "Clean");
    }

    #[test]
    fn an_application_not_seen_yet_gets_a_rule_for_the_program_of_that_name_and_a_note() {
        let (mut a, engine, _dir) = with_apps();
        let outcome = run_line(&mut a, &["--app-preset=bf6.exe=Gaming"]);
        assert!(!outcome.failed, "not an error: {}", outcome.stderr);
        assert!(
            outcome
                .stderr
                .starts_with("note: CrossFX has not seen an application called \"bf6.exe\"")
                && outcome
                    .stderr
                    .contains("kept for the program \"bf6.exe\" and runs once it plays"),
            "{}",
            outcome.stderr
        );
        assert_eq!(a.app_rules().apps.len(), 1);
        assert_eq!(a.app_rules().apps[0].key, key("bf6.exe", "", ""));
        assert_eq!(a.app_rules().apps[0].output_preset, "Gaming");
        assert_eq!(
            routes_sent(&engine),
            Some(vec![triple(OUT, "bf6.exe", "Gaming")]),
            "the engine has the rule before the game plays"
        );

        // The game starts: the rule was waiting for it. On Linux the program rule covers it as
        // it is; on Windows the executable's FileDescription replaces the provisional empty name
        // and the engine is given the renamed rule at once.
        play(&mut a, &engine, vec![stream(1, OUT, &battlefield())]);
        if crossfx_core::PLATFORM.app_presets_at_once {
            assert_eq!(routes_sent(&engine), None, "nothing new to say");
            assert_eq!(a.app_rules().apps[0].key, key("bf6.exe", "", ""));
        } else {
            assert_eq!(
                routes_sent(&engine),
                Some(vec![triple(OUT, "Battlefield 6", "Gaming")]),
                "the renamed rule reaches the engine at once"
            );
            assert_eq!(
                a.app_rules().apps[0].key,
                key("bf6.exe", "Battlefield 6", "")
            );
        }
        assert_eq!(
            a.app_rules().apps.len(),
            1,
            "the game is the program of the rule"
        );

        let outcome = run_line(&mut a, &["--app-input-preset=OBS=Headset"]);
        if crossfx_core::PLATFORM.app_input_presets {
            assert!(
                outcome.stderr.contains("once it records"),
                "{}",
                outcome.stderr
            );
        } else {
            assert!(outcome.failed);
            assert_eq!(
                outcome.stderr,
                "presets for applications that record are not available on Windows"
            );
        }
    }

    #[test]
    fn a_flatpak_id_or_a_name_not_seen_yet_is_kept_as_what_it_is_and_the_note_says_so() {
        let (mut a, engine, _dir) = with_apps();
        let lane = if crossfx_core::PLATFORM.app_input_presets {
            IN
        } else {
            OUT
        };
        let runs = if crossfx_core::PLATFORM.app_input_presets {
            "records"
        } else {
            "plays"
        };
        // The manual's own example, on a first run.
        let flag = if crossfx_core::PLATFORM.app_input_presets {
            "--app-input-preset="
        } else {
            "--app-preset="
        };
        let preset = if crossfx_core::PLATFORM.app_input_presets {
            "Headset"
        } else {
            "Volume Boost"
        };
        let outcome = run_line(&mut a, &[&format!("{flag}com.discordapp.Discord={preset}")]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert!(
            outcome.stderr.contains(&format!(
                "kept for the Flatpak \"com.discordapp.Discord\" and runs once it {runs}"
            )),
            "{}",
            outcome.stderr
        );
        let outcome = run_line(&mut a, &["--app-preset=Battlefield 6=Gaming"]);
        assert!(
            outcome
                .stderr
                .contains("kept for the application called \"Battlefield 6\""),
            "{}",
            outcome.stderr
        );
        assert_eq!(
            chosen(&a, &key("", "", "com.discordapp.Discord"), lane),
            preset
        );
        assert_eq!(chosen(&a, &key("", "Battlefield 6", ""), OUT), "Gaming");

        // Both start: each is its rule's application, and no second rule is added for either.
        play(
            &mut a,
            &engine,
            vec![stream(1, IN, &discord()), stream(2, OUT, &battlefield())],
        );
        assert_eq!(a.app_rules().apps.len(), 2, "{:?}", a.app_rules());
        assert_eq!(chosen(&a, &discord(), lane), preset);
        assert_eq!(chosen(&a, &battlefield(), OUT), "Gaming");
    }

    #[test]
    fn a_cold_start_holds_a_name_it_does_not_know_and_says_so() {
        let (mut a, engine, _dir) = with_apps();
        a.hold_app_presets();
        let outcome = run_line(&mut a, &["--app-preset=Firefox=Music"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert!(
            outcome
                .stderr
                .starts_with("note: CrossFX remembers no application called \"Firefox\"")
                && outcome
                    .stderr
                    .contains("or else for the program \"Firefox\""),
            "{}",
            outcome.stderr
        );
        assert!(a.app_rules().apps.is_empty());

        // Firefox plays under a program of another name: the name reaches it.
        let firefox = key("firefox-bin", "Firefox", "");
        play(&mut a, &engine, vec![stream(1, OUT, &firefox)]);
        assert_eq!(chosen(&a, &firefox, OUT), "Music");
        assert_eq!(a.app_rules().apps.len(), 1);
    }

    #[test]
    fn a_program_name_with_nothing_after_its_last_separator_names_no_application() {
        let (mut a, _engine, _dir) = with_apps();
        for app in ["/", "C:\\Games\\"] {
            let outcome = run_line(&mut a, &["--app-preset", &format!("{app}=Gaming")]);
            assert!(outcome.failed, "{app}");
            assert_eq!(outcome.stderr, "no application was named", "{app}");
        }
        assert!(a.app_rules().apps.is_empty());
    }

    #[test]
    fn following_the_lane_for_an_application_not_seen_adds_nothing() {
        let (mut a, _engine, _dir) = with_apps();
        let outcome = run_line(&mut a, &["--app-preset=ghost=default"]);
        assert!(!outcome.failed);
        assert!(
            outcome.stderr.contains("follows CrossFX's preset already"),
            "{}",
            outcome.stderr
        );
        assert!(a.app_rules().apps.is_empty());
    }

    #[test]
    fn default_takes_an_applications_preset_away_and_its_route_with_it() {
        let (mut a, engine, _dir) = with_apps();
        play(&mut a, &engine, vec![stream(1, OUT, &battlefield())]);
        run_line(&mut a, &["--app-preset=bf6.exe=Gaming"]);
        assert!(routes_sent(&engine).is_some_and(|routes| routes.len() == 1));

        for follow in ["bf6.exe=default", "bf6.exe=follow", "bf6.exe="] {
            run_line(&mut a, &["--app-preset=bf6.exe=Gaming"]);
            let _ = engine.take_sent();
            let outcome = run_line(&mut a, &["--app-preset", follow]);
            assert!(
                !outcome.failed && outcome.stderr.is_empty(),
                "{follow}: {}",
                outcome.stderr
            );
            assert_eq!(chosen(&a, &battlefield(), OUT), "", "{follow}");
            assert_eq!(routes_sent(&engine), Some(Vec::new()), "{follow}");
        }
    }

    #[test]
    fn an_unknown_preset_is_refused_and_changes_nothing_not_even_a_new_rule() {
        let (mut a, engine, _dir) = with_apps();
        play(&mut a, &engine, vec![stream(1, OUT, &battlefield())]);
        let _ = engine.take_sent();

        let outcome = run_line(&mut a, &["--app-preset=ghost=Nope"]);
        assert!(outcome.failed);
        assert_eq!(outcome.stderr, "no output preset is called \"Nope\"");
        assert_eq!(a.app_rules().apps.len(), 1, "no rule for the ghost");

        // A preset only the other lane has: said where it is, as `--preset` says it.
        let outcome = run_line(&mut a, &["--app-preset=bf6.exe=Headset"]);
        assert!(outcome.failed);
        assert_eq!(
            outcome.stderr,
            "no output preset is called \"Headset\"; it is an input preset, which \
             --app-input-preset gives"
        );
        let outcome = run_line(&mut a, &["--app-input-preset=bf6.exe=Gaming"]);
        if crossfx_core::PLATFORM.app_input_presets {
            assert_eq!(
                outcome.stderr,
                "no input preset is called \"Gaming\"; it is an output preset, which --app-preset \
                 gives"
            );
        } else {
            assert_eq!(
                outcome.stderr,
                "presets for applications that record are not available on Windows"
            );
        }
        // Preset names are exact, as `--preset` takes them.
        assert!(run_line(&mut a, &["--app-preset=bf6.exe=gaming"]).failed);
        assert_eq!(chosen(&a, &battlefield(), OUT), "");
        assert_eq!(routes_sent(&engine), None);

        // A refusal does not stop the rest of the line, and still fails it.
        let outcome = run_line(
            &mut a,
            &["--app-preset=bf6.exe=Nope", "--app-preset=bf6.exe=Gaming"],
        );
        assert!(outcome.failed);
        assert_eq!(chosen(&a, &battlefield(), OUT), "Gaming");
    }

    #[test]
    fn list_apps_puts_the_running_applications_first_with_what_they_run_through_now() {
        let (mut a, engine, _dir) = with_apps();
        // Brave played and quit; the game and the voice chat play now.
        play(&mut a, &engine, vec![stream(1, OUT, &brave())]);
        run_line(&mut a, &["--app-preset=brave=Volume Boost"]);
        play(
            &mut a,
            &engine,
            vec![
                on_route(2, OUT, &battlefield(), "Gaming"),
                stream(3, IN, &discord()),
            ],
        );
        run_line(&mut a, &["--app-preset=bf6.exe=Gaming"]);

        let outcome = run_line(&mut a, &["--list-apps", "--json"]);
        assert!(!outcome.failed && outcome.window.is_empty());
        let listing: Value = serde_json::from_str(&outcome.stdout).expect("one JSON object");
        assert_eq!(listing["schema"], STATUS_SCHEMA);
        assert_eq!(
            listing["apps"],
            serde_json::json!([
                {
                    "name": "Battlefield 6", "binary": "bf6.exe", "flatpak": "",
                    "running": true, "output_preset": "Gaming", "input_preset": null,
                    "routed": {"output": "Gaming", "input": null}
                },
                {
                    "name": "Discord", "binary": "Discord", "flatpak": "com.discordapp.Discord",
                    "running": true, "output_preset": null, "input_preset": null,
                    "routed": {"output": null, "input": null}
                },
                {
                    "name": "Brave", "binary": "brave", "flatpak": "",
                    "running": false, "output_preset": "Volume Boost", "input_preset": null,
                    "routed": {"output": null, "input": null}
                },
            ])
        );

        let plain = run_line(&mut a, &["--list-apps"]).stdout;
        assert_eq!(
            plain.lines().collect::<Vec<_>>(),
            [
                "name=\"Battlefield 6\" binary=bf6.exe flatpak=\"\" running=true \
                 output_preset=Gaming input_preset= routed.output=Gaming routed.input=",
                "name=Discord binary=Discord flatpak=com.discordapp.Discord running=true \
                 output_preset= input_preset= routed.output= routed.input=",
                "name=Brave binary=brave flatpak=\"\" running=false \
                 output_preset=\"Volume Boost\" input_preset= routed.output= routed.input=",
            ]
        );
    }

    #[test]
    fn list_apps_with_nothing_remembered_prints_nothing_or_an_empty_list() {
        let (mut a, _engine, _dir) = with_apps();
        assert_eq!(run_line(&mut a, &["--list-apps"]).stdout, "");
        assert_eq!(
            run_line(&mut a, &["--list-apps", "--json"]).stdout,
            format!(r#"{{"schema":{STATUS_SCHEMA},"apps":[]}}"#)
        );
    }

    #[test]
    fn the_status_document_carries_every_application_under_apps() {
        let (mut a, engine, _dir) = with_apps();
        if crossfx_core::PLATFORM.app_input_presets {
            play(
                &mut a,
                &engine,
                vec![on_route(1, IN, &discord(), "Headset")],
            );
            run_line(&mut a, &["--app-input-preset=discord=Headset"]);
        } else {
            play(
                &mut a,
                &engine,
                vec![on_route(1, OUT, &battlefield(), "Gaming")],
            );
            run_line(&mut a, &["--app-preset=bf6.exe=Gaming"]);
        }
        let document = status(&mut a);
        let apps = document["apps"].as_array().expect("an array");
        assert_eq!(apps.len(), 1);
        let keys: Vec<&str> = apps[0]
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        let mut expected = [
            "name",
            "binary",
            "flatpak",
            "running",
            "output_preset",
            "input_preset",
            "routed",
        ];
        expected.sort_unstable();
        assert_eq!(keys, expected);
        if crossfx_core::PLATFORM.app_input_presets {
            assert_eq!(apps[0]["input_preset"], "Headset");
            assert_eq!(apps[0]["routed"]["input"], "Headset");
        } else {
            assert_eq!(apps[0]["output_preset"], "Gaming");
            assert_eq!(apps[0]["routed"]["output"], "Gaming");
        }
        assert_eq!(
            document["apps"],
            serde_json::from_str::<Value>(&run_line(&mut a, &["--list-apps", "--json"]).stdout)
                .expect("JSON")["apps"],
            "the same list --list-apps prints"
        );
        // A headless instance remembers nothing, and says so with an empty list.
        assert_eq!(status(&mut app())["apps"], serde_json::json!([]));
    }

    #[test]
    fn list_apps_without_an_instance_reads_the_store_and_leaves_a_bad_one_where_it_is() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("apps.toml");

        let missing = store_listing(&path, true);
        assert!(!missing.failed);
        assert_eq!(
            missing.stdout,
            format!(r#"{{"schema":{STATUS_SCHEMA},"apps":[]}}"#)
        );
        assert!(!path.exists(), "a question creates nothing");

        let mut rules = AppRules::default();
        rules.upsert(&battlefield(), OUT, "Gaming", 20);
        rules.seen(&brave(), 30);
        rules.save_to(&path).expect("write the store");
        let listed = store_listing(&path, false);
        assert!(!listed.failed, "{}", listed.stderr);
        assert_eq!(
            listed.stdout.lines().collect::<Vec<_>>(),
            [
                "name=Brave binary=brave flatpak=\"\" running=false output_preset= \
                 input_preset= routed.output= routed.input=",
                "name=\"Battlefield 6\" binary=bf6.exe flatpak=\"\" running=false \
                 output_preset=Gaming input_preset= routed.output= routed.input=",
            ],
            "nothing runs, so the most recently seen first"
        );

        std::fs::write(&path, "[[app]\nbinary = ").expect("write a broken store");
        let broken = store_listing(&path, true);
        assert!(broken.failed);
        assert!(broken.stdout.is_empty());
        assert!(broken.stderr.contains("does not load"), "{}", broken.stderr);
        assert!(path.exists(), "left where it is");
        assert!(!AppRules::bad_path(&path).exists(), "not moved aside");
    }

    /// What `main` does with `args` once it holds the lock and so knows no CrossFX runs.
    fn without_an_instance(args: &[&str], store: &Path) -> Option<Outcome> {
        let cli =
            crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args.iter().copied()))
                .expect("parses");
        answer_without_an_instance(
            &cli.commands(),
            store,
            Path::new("/nonexistent/settings.toml"),
        )
    }

    /// [`without_an_instance`] for a line about devices: the settings file is `settings`.
    fn forget_without_an_instance(args: &[&str], settings: &Path) -> Option<Outcome> {
        let cli =
            crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args.iter().copied()))
                .expect("parses");
        answer_without_an_instance(
            &cli.commands(),
            Path::new("/nonexistent/apps.toml"),
            settings,
        )
    }

    #[test]
    fn a_line_starts_an_instance_exactly_when_nothing_answers_it_without_one() {
        // `starts_an_instance` is `answer_without_an_instance` read without its side effects
        // (review C, ap2-1): the two cannot drift apart, or a start would wait for an instance
        // it must leave, or a probe would be made to wait.
        let lines: &[&[&str]] = &[
            &[],
            &["--hide"],
            &["--power=on"],
            &["--preset=Rock"],
            &["--next-preset"],
            &["--output=Speakers"],
            &["--status"],
            &["--status", "--json"],
            &["--watch"],
            &["--watch", "--json"],
            &["--list-apps"],
            &["--list-apps", "--json"],
            &["--watch", "--list-apps"],
            &["--browser-install-url"],
            &["--quit"],
            &["--quit", "--forget-device=USB Dock"],
            &["--forget-device=USB Dock"],
            &["--forget-device=USB Dock", "--power=on"],
            &["--next-output"],
            &["--next-input"],
            &["--power=on", "--next-output"],
            &["--output=Speakers", "--next-input"],
        ];
        for line in lines {
            let cli = crate::cli::Cli::try_parse_from(
                std::iter::once("crossfx").chain(line.iter().copied()),
            )
            .expect("parses");
            assert_eq!(
                starts_an_instance(&cli.commands()),
                without_an_instance(line, Path::new("/nonexistent/apps.toml")).is_none(),
                "{line:?}"
            );
        }
        assert!(starts_an_instance(&[]), "a bare `crossfx` is the start");
        assert!(!starts_an_instance(&[Command::Status { json: false }]));
    }

    /// A settings file at `path` that remembers the laptop's speakers and a dock with a sink and
    /// a source under one description.
    fn settings_with_a_dock(path: &Path) -> crossfx_core::Settings {
        let mut settings = crossfx_core::Settings::default();
        settings.remember_device_preset("alsa_output.speakers", "Speakers", "Music", "", OUT);
        settings.remember_device_preset("alsa_output.dock", "USB Dock", "Gaming", "", OUT);
        settings.remember_device_preset("alsa_input.dock", "USB Dock", "Loud", "", IN);
        settings.save_to(path).expect("write the settings");
        settings
    }

    fn remembered(path: &Path) -> Vec<(String, DeviceDirection)> {
        crossfx_core::Settings::load_from(path)
            .device_configs
            .iter()
            .map(|config| (config.device_id.clone(), config.direction))
            .collect()
    }

    #[test]
    fn forget_device_with_no_crossfx_running_forgets_from_the_settings_file_and_starts_nothing() {
        // 0.4.0 finisher F8: at a cold start `--forget-device` used to be run by the new instance
        // before PipeWire had listed a device, refused, and the script's process stayed on as
        // CrossFX. Now it is answered from the file, with an exit status, and nothing starts.
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);

        let answer = forget_without_an_instance(&["--forget-device=alsa_output.dock"], &path)
            .expect("answered, nothing started");
        assert!(!answer.failed, "{}", answer.stderr);
        assert!(answer.stderr.is_empty(), "{}", answer.stderr);
        assert!(answer.stdout.is_empty());
        assert!(answer.window.is_empty());
        assert_eq!(
            remembered(&path),
            [
                ("alsa_output.speakers".to_owned(), OUT),
                ("alsa_input.dock".to_owned(), IN),
            ],
            "by node.name: that entry alone"
        );
    }

    #[test]
    fn forget_device_by_description_with_no_crossfx_running_forgets_both_lanes_entries() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let answer = forget_without_an_instance(&["--forget-device", "USB Dock"], &path)
            .expect("answered, nothing started");
        assert!(!answer.failed, "{}", answer.stderr);
        assert_eq!(
            remembered(&path),
            [("alsa_output.speakers".to_owned(), OUT)]
        );
        let settings = crossfx_core::Settings::load_from(&path);
        assert_eq!(
            settings.preset_for_device("alsa_output.speakers", OUT),
            Some("Music"),
            "the rest of the file is as it was"
        );
    }

    #[test]
    fn with_no_crossfx_running_every_device_counts_as_unplugged() {
        // Nothing is attached to the speakers while CrossFX is not running, and the next start
        // learns them as a first start would: the running instance's "unplug it first" has no
        // reason here.
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let answer = forget_without_an_instance(&["--forget-device=Speakers"], &path)
            .expect("answered, nothing started");
        assert!(!answer.failed, "{}", answer.stderr);
        assert!(
            !remembered(&path)
                .iter()
                .any(|(id, _)| id == "alsa_output.speakers")
        );
    }

    #[test]
    fn forget_device_with_no_crossfx_running_refuses_a_name_neither_list_has_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let before = std::fs::read_to_string(&path).expect("read");
        let answer = forget_without_an_instance(&["--forget-device=Nothing Like It"], &path)
            .expect("answered, nothing started");
        assert!(answer.failed);
        assert!(
            answer
                .stderr
                .contains("neither device priority list has a device called"),
            "{}",
            answer.stderr
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
    }

    #[test]
    fn forget_device_with_no_settings_file_is_refused_and_creates_none() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        let answer = forget_without_an_instance(&["--forget-device=USB Dock"], &path)
            .expect("answered, nothing started");
        assert!(answer.failed);
        assert!(!path.exists(), "a refusal creates nothing");
    }

    #[test]
    fn forget_device_leaves_a_settings_file_that_does_not_load_where_it_is() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "power = \"yes\"\n[[device_configs\n").expect("write");
        let answer = forget_without_an_instance(&["--forget-device=USB Dock"], &path)
            .expect("answered, nothing started");
        assert!(answer.failed);
        assert!(answer.stderr.contains("does not load"), "{}", answer.stderr);
        assert!(path.exists(), "left where it is");
        assert!(
            !crossfx_core::Settings::bad_path(&path).exists(),
            "not moved aside"
        );
    }

    /// N10-2: what is printed ends in scripts' logs, and the hearing check's numbers in none.
    #[test]
    fn forget_device_names_the_line_that_does_not_load_and_does_not_quote_it() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        let text = "[[output_calibrations]]\nhearing_left_at = [-52.0, -55.0,, ]\n";
        std::fs::write(&path, text).expect("write");
        let answer = forget_without_an_instance(&["--forget-device=USB Dock"], &path)
            .expect("answered, nothing started");
        assert!(answer.failed);
        assert!(
            answer.stderr.contains("does not load: line 2: "),
            "{}",
            answer.stderr
        );
        assert!(!answer.stderr.contains("-52"), "{}", answer.stderr);
    }

    #[test]
    fn forget_device_beside_options_that_start_crossfx_starts_it_and_is_done_to_the_file_first() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let args = ["--forget-device=USB Dock", "--power=on"];
        assert!(
            forget_without_an_instance(&args, &path).is_none(),
            "CrossFX starts"
        );
        let cli = crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args))
            .expect("parses");
        // What `main` does before it reads the settings.
        let forgotten = forget_in_the_settings_file(&cli.commands(), &path);
        assert!(!forgotten.failed, "{}", forgotten.stderr);
        assert_eq!(
            remembered(&path),
            [("alsa_output.speakers".to_owned(), OUT)]
        );
        assert!(
            !cli.cold_start_commands()
                .iter()
                .any(|command| matches!(command, Command::ForgetDevice(_))),
            "and step 4 does not run it again"
        );
    }

    #[test]
    fn a_line_without_forget_device_leaves_the_settings_file_alone() {
        let path = Path::new("/nonexistent/settings.toml");
        let outcome = forget_in_the_settings_file(&[Command::Power(PowerCommand::On)], path);
        assert!(!outcome.failed);
        assert!(outcome.stderr.is_empty());
    }

    #[test]
    fn quit_beside_forget_device_without_an_instance_forgets_the_device_and_says_not_running() {
        // FA: a running CrossFX forgets the device and then quits; with none running the line
        // was answered by `--quit` alone, exit 0, and the device stayed in the settings file.
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let answer = forget_without_an_instance(&["--forget-device=USB Dock", "--quit"], &path)
            .expect("answered, nothing started");
        assert_eq!(answer.stderr, NOT_RUNNING);
        assert!(!answer.failed);
        assert_eq!(
            remembered(&path),
            [("alsa_output.speakers".to_owned(), OUT)],
            "forgotten from the file, as the running instance would have"
        );
    }

    #[test]
    fn quit_beside_a_forget_device_the_settings_file_refuses_fails_with_both_words() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("settings.toml");
        settings_with_a_dock(&path);
        let answer = forget_without_an_instance(&["--forget-device=Nothing Here", "--quit"], &path)
            .expect("answered, nothing started");
        assert!(answer.failed, "the refusal is the line's");
        assert!(
            answer
                .stderr
                .contains("neither device priority list has a device called"),
            "{}",
            answer.stderr
        );
        assert!(answer.stderr.ends_with(NOT_RUNNING), "{}", answer.stderr);
        assert_eq!(remembered(&path).len(), 3);
    }

    #[test]
    fn a_report_beside_forget_device_is_a_parse_error_rather_than_a_silent_drop() {
        // FA: `--status --forget-device=Dock` printed the status, exit 0, and forgot nothing.
        for report in ["--status", "--watch", "--list-apps", "--self-test"] {
            let parsed =
                crate::cli::Cli::try_parse_from(["crossfx", report, "--forget-device=Dock"]);
            let err = parsed.expect_err(report);
            assert_eq!(err.exit_code(), 2, "{report}: {err}");
        }
    }

    #[test]
    fn a_line_with_watch_and_list_apps_is_the_store_listing_when_no_instance_runs() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("apps.toml");
        let mut rules = AppRules::default();
        rules.upsert(&battlefield(), OUT, "Gaming", 20);
        rules.save_to(&path).expect("write the store");

        for args in [
            &["--watch", "--list-apps"][..],
            &["--list-apps", "--watch", "--meters"][..],
            &["--quit", "--list-apps"][..],
        ] {
            let answer = without_an_instance(args, &path).expect("answered, nothing started");
            assert_eq!(
                answer.stdout,
                store_listing(&path, false).stdout,
                "{args:?}"
            );
            assert!(answer.stdout.contains("output_preset=Gaming"), "{args:?}");
            assert!(answer.stderr.is_empty(), "{args:?}: {}", answer.stderr);
            assert!(!answer.failed, "{args:?}");
        }
        let json = without_an_instance(&["--watch", "--list-apps", "--json"], &path)
            .expect("answered, nothing started");
        assert_eq!(json.stdout, store_listing(&path, true).stdout);
    }

    #[test]
    fn a_question_only_a_running_instance_can_answer_fails_without_one() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let path = dir.path().join("apps.toml");
        for args in [
            &["--status"][..],
            &["--status", "--json"][..],
            &["--watch"][..],
            &["--watch", "--meters", "--json"][..],
            // `--status` wins over `--list-apps` for a running instance as well.
            &["--list-apps", "--status"][..],
            &["--quit", "--status"][..],
            &["--quit", "--watch"][..],
        ] {
            let answer = without_an_instance(args, &path).expect("answered, nothing started");
            assert_eq!(answer.stderr, NOT_RUNNING, "{args:?}");
            assert!(answer.stdout.is_empty(), "{args:?}");
            assert!(answer.failed, "{args:?}");
        }
        assert!(!path.exists(), "a question creates nothing");
    }

    #[test]
    fn quit_without_an_instance_says_so_and_is_not_a_failure() {
        let path = Path::new("/nonexistent/apps.toml");
        for args in [&["--quit"][..], &["--power=on", "--quit"][..]] {
            let answer = without_an_instance(args, path).expect("answered, nothing started");
            assert_eq!(answer.stderr, NOT_RUNNING, "{args:?}");
            assert!(answer.stdout.is_empty(), "{args:?}");
            assert!(!answer.failed, "{args:?}");
            assert!(answer.window.is_empty(), "{args:?}");
        }
    }

    #[test]
    fn a_line_that_does_something_starts_crossfx_when_none_runs() {
        let path = Path::new("/nonexistent/apps.toml");
        for args in [
            &[][..],
            &["--hide"][..],
            &["--power=on", "--preset=Gaming"][..],
            &["--app-preset=bf6.exe=Gaming"][..],
            &["--activated"][..],
            &["--next-preset"][..],
            &["--set_band_gain=0:3", "--set_effect=bass:5"][..],
            &["--toggle-window"][..],
        ] {
            assert!(without_an_instance(args, path).is_none(), "{args:?}");
        }
    }

    #[test]
    fn next_output_or_next_input_with_no_crossfx_running_is_refused_and_starts_nothing() {
        // A start has no device to step from: its lanes attach once PipeWire has listed the
        // devices, to the device their own rules pick. The line used to start CrossFX and drop the
        // step without a word.
        let path = Path::new("/nonexistent/apps.toml");
        for (args, option, pick) in [
            (&["--next-output"][..], "--next-output", "--output=NAME"),
            (&["--next-input"][..], "--next-input", "--input=NAME"),
            (
                &["--next-output", "--preset=Gaming"][..],
                "--next-output",
                "--output=NAME",
            ),
            (
                &["--forget-device=Old Dock", "--next-input"][..],
                "--next-input",
                "--input=NAME",
            ),
        ] {
            let answer = without_an_instance(args, path).expect("answered, nothing started");
            assert!(answer.failed, "{args:?}");
            assert!(
                answer.stderr.starts_with(NOT_RUNNING)
                    && answer.stderr.contains(option)
                    && answer.stderr.contains(pick)
                    && answer.stderr.contains("nothing was started"),
                "{args:?}: {}",
                answer.stderr
            );
            assert!(answer.stdout.is_empty(), "{args:?}");
            assert!(answer.window.is_empty(), "{args:?}");
        }
    }

    #[test]
    fn a_start_carries_out_the_band_lists_the_effects_and_the_preset_commands() {
        // What `main` runs in step 4 for a keybind's `crossfx --next-preset --set_band_gain=0:3
        // --set_effect=bass:5` that finds no CrossFX running, on the preset the start selected.
        // The original's `initConfig` drops all three without a word, and so did CrossFX.
        let mut a = app_with_presets("cold-start");
        run(
            &mut a,
            &[Command::Preset(PresetCommand::Select("Alpha".to_owned()))],
        );
        let cli = crate::cli::Cli::try_parse_from([
            "crossfx",
            "--next-preset",
            "--set_band_gain=0:3",
            "--set_effect=bass:5",
        ])
        .expect("parses");
        let outcome = run(&mut a, &cli.cold_start_commands());
        assert!(!outcome.failed, "{}", outcome.stderr);
        let preset = a.state.preset().expect("a preset is selected");
        assert_eq!(preset.name, "Beta");
        assert!(preset.modified, "the band and the effect are edits to it");
        assert_eq!(a.state.eq_bands[0].boost_db, 3.0);
        assert_eq!(a.state.effect(Effect::Bass), 5.0);
    }

    // ---- «Как в оригинальном FxSound LLC» (A9) --------------------------------------------------

    use crossfx_core::WindowsParity;
    use crossfx_core::parity::{FULL_NOT_YET, FULL_REFUSAL};

    // Everything's own tests are ignored until W4 (0.6.0) offers it; until then every path
    // refuses it with `FULL_NOT_YET`.

    #[test]
    fn everything_is_refused_in_this_version_whatever_is_in_use_and_with_force_too() {
        let mut a = app();
        for level in ["interface", "sound"] {
            let _ = a.drain_events();
            for line in [
                vec!["--windows-parity=full"],
                vec!["--windows-parity=Everything"],
                vec!["--windows-parity=full", "--force"],
            ] {
                let outcome = run_line(&mut a, &line);
                assert!(outcome.failed, "{line:?}");
                assert_eq!(outcome.stderr, FULL_NOT_YET, "{line:?}");
                assert_eq!(a.drain_events(), [], "{line:?}: nothing happened");
            }
            assert!(!run_line(&mut a, &[&format!("--windows-parity={level}")]).failed);
            let outcome = run_line(&mut a, &["--windows-parity=full", "--force"]);
            assert!(outcome.failed);
            assert_eq!(a.windows_parity().key(), level, "unchanged");
            assert_eq!(status(&mut a)["windows_parity"], level);
        }
        assert!(FULL_NOT_YET.contains("later version"), "{FULL_NOT_YET}");
    }

    #[test]
    fn windows_parity_is_saved_reported_and_said_on_the_stream() {
        let mut a = app();
        let _ = a.drain_events();
        for (option, level) in [
            ("interface", WindowsParity::Interface),
            ("SOUND", WindowsParity::Sound),
            ("off", WindowsParity::Off),
        ] {
            let outcome = run_line(&mut a, &[&format!("--windows-parity={option}")]);
            assert!(!outcome.failed, "{option}: {}", outcome.stderr);
            assert!(
                outcome.window.is_empty(),
                "a set option leaves the window alone"
            );
            assert_eq!(a.settings().windows_parity, level);
            assert_eq!(a.windows_parity(), level);
            let json = status(&mut a);
            assert_eq!(json["windows_parity"], level.key(), "{option}");
            assert_eq!(json["apps_hidden"], level.full(), "{option}");
            assert_eq!(json["input"]["hidden"], level.full(), "{option}");
            assert_eq!(line(&status_lines(&mut a), "windows_parity"), level.key());
            assert_eq!(
                a.drain_events(),
                [crate::events::AppEvent::WindowsParity { level }],
                "{option}"
            );
            assert_eq!(a.unsaid_changes(), [], "{option}");
        }
        // The same level again says nothing.
        let outcome = run_line(&mut a, &["--windows-parity=off"]);
        assert!(!outcome.failed);
        assert_eq!(a.drain_events(), []);
    }

    #[test]
    fn the_status_document_names_the_parity_level_and_hides_nothing_below_everything() {
        let mut a = app();
        let json = status(&mut a);
        assert_eq!(json["schema"], 1);
        assert_eq!(json["windows_parity"], "off");
        assert_eq!(json["apps_hidden"], false);
        assert_eq!(json["input"]["hidden"], false);
    }

    #[test]
    fn with_microphone_processing_off_the_microphone_stays_shown_and_its_commands_run() {
        // 1.0's switch hid the microphone on Windows; since 1.1.0 it is an ordinary feature on
        // both platforms (`Platform::microphone_by_default`), and the key it left behind hides
        // nothing. What a hidden microphone refuses is still refused at «Like the original
        // FxSound LLC» = Everything, which this version does not offer.
        let mut a = app();
        a.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        assert_eq!(a.state.direction, DeviceDirection::Input);
        a.set_windows_microphone(false);
        assert!(!a.microphone_hidden());
        assert_eq!(a.state.direction, DeviceDirection::Input);
        let json = status(&mut a);
        assert_eq!(json["input"]["hidden"], false);
        assert_eq!(json["input"]["enabled"], false);

        for line in [
            &["--next-input"][..],
            &["--edit=input"][..],
            &["--noise-suppression=strong"][..],
            &["--input=off"][..],
        ] {
            let outcome = run_line(&mut a, line);
            assert!(!outcome.failed, "{line:?}: {}", outcome.stderr);
            assert_ne!(outcome.stderr, MICROPHONE_HIDDEN, "{line:?}");
        }
        assert!(!run_line(&mut a, &["--edit=output"]).failed);
        a.set_windows_microphone(true);
        assert!(!a.microphone_hidden());
        assert!(!run_line(&mut a, &["--edit=input"]).failed);
        assert_eq!(a.state.direction, DeviceDirection::Input);
    }

    #[test]
    fn the_status_text_has_no_line_for_a_hidden_microphones_device_or_preset() {
        let app = app();
        let mut doc = status_document(&app);
        let has = |doc: &StatusDocument, key: &str| {
            status_report_of(&app, doc)
                .lines()
                .any(|line| line.starts_with(key))
        };
        for hidden in [false, true] {
            doc.input.hidden = hidden;
            for key in ["input: ", "input_preset: "] {
                assert_eq!(has(&doc, key), !hidden, "{key}");
            }
            assert!(has(&doc, "output: ") && has(&doc, "output_preset: "));
        }
    }

    #[test]
    #[ignore = "Everything is offered from 0.6.0 (W4)"]
    fn a_move_to_everything_that_would_take_the_microphone_away_is_refused_without_force() {
        let mut a = app();
        devices_arrive(&mut a);
        run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_input.pci".into(),
            ))],
        );
        assert!(a.parity_would_take_away());
        let _ = a.drain_events();

        let outcome = run_line(&mut a, &["--windows-parity=full"]);
        assert!(outcome.failed);
        assert_eq!(outcome.stderr, FULL_REFUSAL);
        assert_eq!(a.settings().windows_parity, WindowsParity::Off, "unchanged");
        assert_eq!(a.drain_events(), [], "nothing happened, so nothing is said");

        // Every other level is no such move.
        for level in ["interface", "sound"] {
            let outcome = run_line(&mut a, &[&format!("--windows-parity={level}")]);
            assert!(!outcome.failed, "{level}: {}", outcome.stderr);
        }
        let outcome = run_line(&mut a, &["--windows-parity=everything", "--force"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.settings().windows_parity, WindowsParity::Full);
        // Already there: nothing to refuse. And back down never is.
        assert!(!run_line(&mut a, &["--windows-parity=full"]).failed);
        assert!(!run_line(&mut a, &["--windows-parity=off"]).failed);
        assert_eq!(a.settings().windows_parity, WindowsParity::Off);
    }

    #[test]
    #[ignore = "Everything is offered from 0.6.0 (W4)"]
    fn a_move_to_everything_with_nothing_in_use_goes_ahead_without_force() {
        let mut a = app();
        assert!(!a.parity_would_take_away());
        let outcome = run_line(&mut a, &["--windows-parity=full"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.settings().windows_parity, WindowsParity::Full);
    }

    #[test]
    fn a_line_that_is_refused_the_move_to_everything_still_does_the_rest() {
        // As every refusal on a line: the command is refused, the others are carried out, and
        // the line fails. Refused for what is in use once Everything is offered; for not being
        // offered yet until then.
        let mut a = app();
        devices_arrive(&mut a);
        run(
            &mut a,
            &[Command::Input(InputCommand::Select(
                "alsa_input.pci".into(),
            ))],
        );
        let outcome = run_line(&mut a, &["--windows-parity=full", "--balance=3"]);
        assert!(outcome.failed);
        assert_eq!(a.settings().windows_parity, WindowsParity::Off);
        assert_eq!(a.state.balance_db, 3.0);
    }

    #[test]
    fn a_line_with_windows_parity_sets_it_before_anything_else_on_it() {
        let cli = crate::cli::Cli::try_parse_from([
            "crossfx",
            "--power=1",
            "--language=fr",
            "--windows-parity=sound",
        ])
        .expect("parses");
        assert_eq!(
            cli.commands().first(),
            Some(&Command::WindowsParity {
                level: WindowsParity::Sound,
                force: false
            })
        );
        assert!(cli.only_sets_things());
        assert!(
            cli.cold_start_commands().contains(&Command::WindowsParity {
                level: WindowsParity::Sound,
                force: false
            }),
            "a start saves it too"
        );
    }

    #[test]
    #[ignore = "Everything is offered from 0.6.0 (W4)"]
    fn a_move_to_everything_that_would_take_an_applications_preset_away_is_refused_without_force() {
        let (mut a, engine, _dir) = with_apps();
        assert!(a.state.device_for(IN).is_none());
        assert!(!a.parity_would_take_away());
        play(
            &mut a,
            &engine,
            vec![on_route(
                7,
                DeviceDirection::Output,
                &battlefield(),
                "Gaming",
            )],
        );
        assert!(a.parity_would_take_away());
        let outcome = run_line(&mut a, &["--windows-parity=full"]);
        assert!(outcome.failed);
        assert_eq!(outcome.stderr, FULL_REFUSAL);
        assert_eq!(a.windows_parity(), WindowsParity::Off);
        let outcome = run_line(&mut a, &["--windows-parity=full", "--force"]);
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.windows_parity(), WindowsParity::Full);
    }
    // ---- «Как в оригинальном FxSound LLC» = Interface: the command line (W3) --------------------

    /// [`run_forwarded`] for `args` as the control socket hands them over from a second `crossfx`.
    fn forward_line(a: &mut App, args: &[&str]) -> Outcome {
        let cli =
            crate::cli::Cli::try_parse_from(std::iter::once("crossfx").chain(args.iter().copied()))
                .expect("parses");
        run_forwarded(a, &cli.commands(), cli.raises_like_windows())
    }

    #[test]
    fn at_interface_a_forwarded_line_with_an_option_windows_has_raises_the_window() {
        // 0.4.0 audit R11 at «Как в оригинальном FxSound LLC» = Interface: step 11 of applyConfig
        // raises the window for every forwarded line (`FxController.cpp:523-531`). At Off it stays
        // down.
        let mut a = app();
        assert!(
            forward_line(&mut a, &["--balance=3"]).window.is_empty(),
            "Off"
        );
        let outcome = forward_line(&mut a, &["--windows-parity=interface", "--balance=3"]);
        assert!(outcome.window.show, "at the level the line itself sets");
        for (line, raises) in [
            (&["--balance=2"][..], true),
            (&["--set_effect=bass:7"][..], true),
            (&["--master_gain=-3", "--toggle-power"][..], true),
            // The keybind options stand in for hotkeys, which raise nothing in the original either.
            (&["--toggle-power"][..], false),
            (&["--next-output"][..], false),
            (&["--output=off"][..], false),
            (&["--status"][..], false),
            (&["--balance=2", "--quit"][..], false),
        ] {
            let outcome = forward_line(&mut a, line);
            assert_eq!(
                outcome.window.show, raises,
                "{line:?}: {:?}",
                outcome.window
            );
        }
        assert!(
            forward_line(&mut a, &["--hide", "--balance=2"]).window.hide
                && !forward_line(&mut a, &["--hide", "--balance=2"]).window.show,
            "a line that says what the window does is taken at its word"
        );
        // D-Bus never raises it: its calls come from keybinds and status bars.
        #[cfg(target_os = "linux")]
        {
            let commands =
                crate::dbus::apply_commands(&["--balance=2".to_owned()]).expect("parses");
            assert!(run_forwarded(&mut a, &commands, false).window.is_empty());
        }
        let outcome = forward_line(&mut a, &["--windows-parity=off", "--balance=2"]);
        assert!(outcome.window.is_empty(), "back at Off, quiet again");
    }

    #[test]
    fn at_interface_a_band_list_sets_the_pairs_that_fit_and_skips_the_rest() {
        // 0.4.0 audit #51 at «Как в оригинальном FxSound LLC» = Interface, as the approved contract
        // words it: apply the valid pairs, skip the rest. At Off the whole list is refused (above).
        let mut a = app();
        a.set_windows_parity(WindowsParity::Interface, false)
            .expect("offered");
        assert_eq!(a.state.eq_bands.len(), 10);
        let outcome = run(
            &mut a,
            &[Command::BandGains(vec![(3, 4.0), (12, 2.0), (30, 6.0)])],
        );
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.state.eq_bands[3].boost_db, 4.0);
        assert_eq!(
            outcome.stderr,
            "note: --set_band_gain: on 10 bands, band 12, band 30 skipped and the rest set"
        );

        let centre = a.state.eq_bands[0].center_hz;
        let outcome = run(
            &mut a,
            &[Command::BandFrequencies(vec![
                (9, 20_000.0),
                (0, 10_000.0),
                (10, 900.0),
            ])],
        );
        assert!(!outcome.failed, "{}", outcome.stderr);
        assert_eq!(a.state.eq_bands[9].center_hz, 20_000.0);
        assert_eq!(a.state.eq_bands[0].center_hz, centre, "out of its range");
        assert_eq!(
            outcome.stderr,
            "note: --set_band_freq: on 10 bands, band 0 at 10000 Hz, band 10 skipped and the rest \
             set"
        );

        let outcome = run(&mut a, &[Command::BandGains(vec![(9, -2.0)])]);
        assert!(
            !outcome.failed && outcome.stderr.is_empty(),
            "a list that fits says nothing: {}",
            outcome.stderr
        );
        assert_eq!(a.state.eq_bands[9].boost_db, -2.0);
    }

    #[test]
    fn at_interface_save_preset_on_a_preset_with_no_unsaved_changes_is_refused_as_on_windows() {
        // 0.4.0 audit #17 at «Как в оригинальном FxSound LLC» = Interface: `--save_preset` saves
        // only unsaved changes (`FxController.cpp:405-411`). At Off it saves a copy (above).
        let tag = "save-no-copy-at-interface";
        let mut a = app_with_presets(tag);
        let user = a.user_dir();
        run(&mut a, &[preset(PresetCommand::Select("Alpha".into()))]);
        a.set_windows_parity(WindowsParity::Interface, false)
            .expect("offered");
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Copy".into()))]);
        assert!(outcome.failed, "a script has to be able to tell");
        assert!(
            outcome.stderr.contains("no unsaved changes")
                && outcome.stderr.contains("--windows-parity=off"),
            "{}",
            outcome.stderr
        );
        assert!(!user.join("Copy.fac").exists(), "nothing was written");

        run(&mut a, &[Command::BandGains(vec![(0, 3.0)])]);
        let outcome = run(&mut a, &[preset(PresetCommand::SaveAs("Copy".into()))]);
        assert!(!outcome.failed, "with changes it saves: {}", outcome.stderr);
        assert!(user.join("Copy.fac").is_file());
    }
}
