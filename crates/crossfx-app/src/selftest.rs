//! `crossfx --self-test [--json]`: is this installation able to run?
//!
//! The question a package's post-install step, a CI leg and a bug report all need answered, and
//! one that "it starts" does not answer: a missing preset directory, a settings file that no
//! longer parses or an unrasterisable tray icon each give a program that starts and then works
//! less than it should. The checks, in order (0.4.0 design §13):
//!
//! 1. the version;
//! 2. where the binary thinks it is installed — `<prefix>/bin/crossfx`, or a cargo `target/`
//!    directory inside the source tree;
//! 3. the factory `.fac` presets and the voice presets, found where the application looks for
//!    them and every one of them parsed;
//! 4. the settings file, parsed **read-only** — `Settings::load` moves a file it cannot parse
//!    aside, which is right for the application and wrong for a test;
//! 5. both processing chains run offline at 48 kHz, the voice chain with RNNoise instantiated and
//!    running, and every sample that comes out finite;
//! 6. the desktop entry, the application and status icons, the systemd user unit, the D-Bus
//!    activation file, the manual page and the AppStream metainfo, under the prefix — `skip` from
//!    the source tree, where they are install-only;
//! 7. the runtime directory the control socket lives in, resolved and usable;
//! 8. PipeWire: `skip` unless `$XDG_RUNTIME_DIR/pipewire-0` exists, and then only whether a server
//!    accepts a connection on it — no protocol is spoken, no node or stream is created, and the
//!    connection is closed straight away;
//! 9. the session bus: `skip` unless `DBUS_SESSION_BUS_ADDRESS` is set.
//!
//! It runs before the single-instance lock, so it works beside a running CrossFX and in a bare
//! container, and it takes no lock, opens no socket of its own, shows no window and writes
//! nothing. The exit status is 1 when any check that ran failed.
//!
//! # On Windows
//!
//! The first five checks are the same, with the presets in the `presets` folder beside
//! `crossfx.exe`, where the installer puts them. Then, in place of the Linux installation's files,
//! its runtime directory, PipeWire and the session bus:
//!
//! 6. `windows_audio`: the Windows audio service (`Audiosrv`) is running — `skip` on a Windows
//!    without one;
//! 7. `virtual_device`: the virtual playback device the sound mode stands on in front of the
//!    speakers, the FxSound driver's or a cable's, with the mode (`… (fxsound-crossfx)`) — the mode
//!    resolved on the facts the engine would read, for the choice in the settings file (item 3.5,
//!    the selector design §7.8); `skip` without the audio service;
//! 8. `audio_mode`: the mode CrossFX would run and the choice, as the text `--status` says it
//!    (`cable (auto)`, `cable (apo), unavailable: in_development`), and a failure where none can
//!    run; `skip` without the audio service. (1.2.0 adds `apo_registration` after it.)
//! 9. `control_pipe`: the control pipe is in use, or free and a pipe of the same security can be
//!    created. Nothing connects to a pipe in use — a running CrossFX would have a caller to
//!    answer — so what holds it is not known here: CrossFX while it runs, or a program that took
//!    the name first and keeps CrossFX from starting. `crossfx --status` tells CrossFX by its
//!    answer; a refusal, or "busy" every time, is another program or a CrossFX that hangs. Only
//!    the first to connect to such a program is told what it is, and that is often CrossFX's own
//!    start at the log-in.
//!
//! Nothing there opens a stream or changes a device; the probe pipe has a name of its own and goes
//! at once.

use crossfx_core::Settings;
use crossfx_core::messages::{DspParams, InputDspParams};
use crossfx_preset::PresetStore;
use crossfx_preset::input::InputPreset;
use serde::Serialize;
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

/// The rate both chains are run at: the one rate RNNoise exists at.
const RATE: f32 = 48_000.0;
/// Half a second of audio through each chain: enough for RNNoise's 960 frames of latency to pass
/// many times over, and cheap enough to run on every install.
const TEST_FRAMES: usize = 24_000;
/// A block size that is not a multiple of RNNoise's 480-sample frame, so the block bridge is
/// exercised the way a PipeWire quantum exercises it.
const TEST_BLOCK: usize = 256;

/// How one check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    /// Not applicable here — no PipeWire in a container, install-only files in the source tree.
    /// Never a failure.
    Skip,
    Fail,
}

impl Status {
    /// The word the line format prints, which is also the JSON value.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Skip => "skip",
            Self::Fail => "fail",
        }
    }
}

/// One check: its name, how it came out and a one-line detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

impl Check {
    fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Ok, detail)
    }

    fn skip(name: &'static str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Skip, detail)
    }

    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self::new(name, Status::Fail, detail)
    }

    fn new(name: &'static str, status: Status, detail: impl Into<String>) -> Self {
        // One line per check, whatever an error message had in it.
        let detail: String = detail.into();
        let detail = detail.split_whitespace().collect::<Vec<_>>().join(" ");
        Self {
            name,
            status,
            detail,
        }
    }
}

/// Every check, and whether the installation passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub version: &'static str,
    pub checks: Vec<Check>,
    /// `true` when no check failed; skipped ones do not count against it.
    pub ok: bool,
}

impl Report {
    #[must_use]
    pub fn new(checks: Vec<Check>) -> Self {
        let ok = checks.iter().all(|c| c.status != Status::Fail);
        Self {
            version: env!("CARGO_PKG_VERSION"),
            checks,
            ok,
        }
    }

    /// Whether no check failed.
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.ok
    }

    /// The process exit status: 0 when nothing failed, 1 otherwise.
    #[must_use]
    pub const fn exit_code(&self) -> i32 {
        if self.ok { 0 } else { 1 }
    }

    /// `name: ok|skip|fail detail`, one line per check.
    #[must_use]
    pub fn to_text(&self) -> String {
        self.checks
            .iter()
            .map(|check| {
                if check.detail.is_empty() {
                    format!("{}: {}", check.name, check.status.key())
                } else {
                    format!("{}: {} {}", check.name, check.status.key(), check.detail)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `{"version":…,"checks":[{"name":…,"status":…,"detail":…}],"ok":…}` on one line.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|err| {
            // A struct of strings and bools has nothing in it that can fail to serialise.
            format!(
                r#"{{"version":"{}","checks":[],"ok":false,"error":"{err}"}}"#,
                self.version
            )
        })
    }

    /// [`Report::to_json`] or [`Report::to_text`].
    #[must_use]
    pub fn render(&self, json: bool) -> String {
        if json { self.to_json() } else { self.to_text() }
    }
}

/// Where the running binary is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// `<prefix>/bin/crossfx`: `/usr`, `/usr/local`, or wherever a tarball was unpacked. On
    /// Windows, `<prefix>\crossfx.exe`: the folder the installer put it in.
    Installed { prefix: PathBuf },
    /// `<root>/target/<profile>/crossfx`, in a checkout: the presets come from `<root>/assets`
    /// and nothing installed is expected to exist.
    SourceTree { root: PathBuf },
}

impl Layout {
    /// Decide from the binary's own path.
    ///
    /// The source tree is recognised by the preset stores' own rule, `source_tree_of`: the
    /// binary in a checkout's `target/debug` or `target/release` — so the two can never disagree
    /// about whether this is a development build. Anything else is an install, and its prefix is
    /// the directory two above the binary, which is what every package and `install.sh` produce —
    /// on Windows the binary's own, as `crossfx_preset::install_data_dirs` has it.
    #[must_use]
    pub fn of_exe(exe: &Path) -> Self {
        if let Some(root) = crossfx_preset::source_tree_of(exe) {
            return Self::SourceTree { root };
        }
        #[cfg(not(windows))]
        let above = exe.parent().and_then(Path::parent);
        #[cfg(windows)]
        let above = exe.parent();
        Self::Installed {
            prefix: above.map_or_else(|| PathBuf::from("/"), Path::to_path_buf),
        }
    }
}

/// Everything the checks look at, gathered once so a test can point every one of them at a
/// scratch directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// The binary, as `current_exe()` reports it.
    pub exe: PathBuf,
    pub layout: Layout,
    /// Where the `.fac` store looks for factory presets, in its order.
    pub factory_preset_dirs: Vec<PathBuf>,
    /// Where the voice presets are looked for; the first directory that has any wins.
    pub voice_preset_dirs: Vec<PathBuf>,
    pub settings_path: PathBuf,
    /// Where the lock and the control socket go (`ipc::runtime_dir`).
    #[cfg(target_os = "linux")]
    pub runtime_dir: PathBuf,
    /// `$XDG_RUNTIME_DIR`, where PipeWire's socket is.
    #[cfg(target_os = "linux")]
    pub xdg_runtime_dir: Option<PathBuf>,
    /// `$DBUS_SESSION_BUS_ADDRESS`.
    #[cfg(target_os = "linux")]
    pub dbus_address: Option<String>,
    /// The control pipe's name (`crate::win::pipe`); `None` when the user's SID cannot be read.
    #[cfg(windows)]
    pub control_pipe: Option<PathBuf>,
    /// Whether to ask this machine's audio service and endpoints — never in a test, whose report
    /// must not depend on the host's devices.
    #[cfg(windows)]
    pub probe_audio: bool,
    /// What the "browser_server" check looks at (item 3.10, design §5.4).
    pub browser: BrowserProbe,
}

/// What the "browser_server" check looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserProbe {
    /// Nothing: a scratch prefix in a test, whose report must not depend on this host's ports.
    Skip,
    /// The running instance's own server: the address it listens on, or `None` while it does not.
    Instance(Option<String>),
    /// Bind each of these ports on `127.0.0.1` and let it go at once: which are free for the
    /// server.
    Ports(Vec<u16>),
    /// An instance runs beside this self-test (`main`, [`instance_runs`]) but did not say its
    /// listening state ([`instance_browser`]: no answer in time, or a CrossFX before 1.1):
    /// connect to each of these ports and hang up, never bind one, so that nothing here holds a
    /// port the instance may be starting its server on (review finding pa3). Its own `--status`
    /// says which one it holds.
    Connect(Vec<u16>),
}

impl Environment {
    /// This process's environment: the directories the application itself would use.
    #[must_use]
    pub fn detect() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        Self {
            layout: Layout::of_exe(&exe),
            factory_preset_dirs: PresetStore::with_default_dirs().factory_dirs().to_vec(),
            voice_preset_dirs: InputPreset::default_dirs(),
            settings_path: Settings::config_path(),
            #[cfg(target_os = "linux")]
            runtime_dir: crate::ipc::runtime_dir(),
            #[cfg(target_os = "linux")]
            xdg_runtime_dir: std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from),
            #[cfg(target_os = "linux")]
            dbus_address: std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .filter(|address| !address.is_empty()),
            #[cfg(windows)]
            control_pipe: crate::win::pipe::default_path().ok(),
            #[cfg(windows)]
            probe_audio: true,
            browser: BrowserProbe::Ports(crate::browser::PORT_CANDIDATES.to_vec()),
            exe,
        }
    }

    /// An installation under `prefix`, with its presets where a package puts them, its settings
    /// and runtime directory inside it too, and neither PipeWire nor a session bus — on Windows,
    /// its presets beside `crossfx.exe`, a control pipe of its own, and no audio probed.
    #[must_use]
    pub fn for_prefix(prefix: &Path) -> Self {
        let presets = installed_presets(prefix);
        Self {
            #[cfg(target_os = "linux")]
            exe: prefix.join("bin/crossfx"),
            #[cfg(windows)]
            exe: prefix.join("crossfx.exe"),
            layout: Layout::Installed {
                prefix: prefix.to_path_buf(),
            },
            factory_preset_dirs: vec![presets.join("Factsoft"), presets.join("BonusPresets")],
            voice_preset_dirs: vec![presets.join("Input")],
            settings_path: prefix.join("config/crossfx/settings.toml"),
            #[cfg(target_os = "linux")]
            runtime_dir: prefix.join("run/crossfx"),
            #[cfg(target_os = "linux")]
            xdg_runtime_dir: None,
            #[cfg(target_os = "linux")]
            dbus_address: None,
            #[cfg(windows)]
            control_pipe: crate::win::pipe::path_in(prefix).ok(),
            #[cfg(windows)]
            probe_audio: false,
            browser: BrowserProbe::Skip,
        }
    }
}

/// Where an installation under `prefix` keeps its shipped presets:
/// `<prefix>/share/crossfx/presets`, or on Windows `<prefix>\presets`, beside the binary.
fn installed_presets(prefix: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        prefix.join("share/crossfx/presets")
    }
    #[cfg(windows)]
    {
        prefix.join("presets")
    }
}

/// Whether a CrossFX instance seems to run beside this self-test: its control pipe's name is in
/// use (Windows; nothing connects to it), or something answers on its control socket (Linux;
/// connected to and hung up at once, as `runtime_dir`'s check does). A program squatting the
/// name looks the same, which only makes the browser check connect rather than bind.
#[must_use]
pub fn instance_runs(env: &Environment) -> bool {
    #[cfg(windows)]
    {
        env.control_pipe
            .as_deref()
            .is_some_and(crate::win::pipe::exists)
    }
    #[cfg(target_os = "linux")]
    {
        socket_answers(&env.runtime_dir.join(crate::ipc::SOCKET_NAME)).is_ok()
    }
}

/// How long the self-test waits for a running instance's `--status --json`.
const INSTANCE_ASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The running instance's browser server as its own `--status --json` says it (design §5.4,
/// review finding R2): `Some(listening)` — the address, or `None` while it does not listen — when
/// the instance answered with a `speed_mode.browser` block; `None` when nothing answered in time,
/// or the answer had no such block (a CrossFX before 1.1). Only reads: `--status` changes nothing
/// in the instance.
#[must_use]
pub fn instance_browser(env: &Environment) -> Option<Option<String>> {
    #[cfg(windows)]
    let channel = env.control_pipe.clone()?;
    #[cfg(target_os = "linux")]
    let channel = env.runtime_dir.join(crate::ipc::SOCKET_NAME);
    let argv = vec![
        "crossfx".to_owned(),
        "--status".to_owned(),
        "--json".to_owned(),
    ];
    let response =
        crate::ipc::forward_to(&channel, &argv, Path::new("/"), INSTANCE_ASK_TIMEOUT).ok()?;
    if !response.ok {
        return None;
    }
    browser_listening_in_status(&response.stdout)
}

/// `speed_mode.browser.listening` of a `--status --json` document: `Some(None)` for its `null`.
fn browser_listening_in_status(json: &str) -> Option<Option<String>> {
    let doc: serde_json::Value = serde_json::from_str(json).ok()?;
    match doc.get("speed_mode")?.get("browser")?.get("listening")? {
        serde_json::Value::Null => Some(None),
        serde_json::Value::String(address) => Some(Some(address.clone())),
        _ => None,
    }
}

/// Run every check.
#[must_use]
pub fn run(env: &Environment) -> Report {
    let mut checks = vec![
        Check::ok("version", env!("CARGO_PKG_VERSION")),
        check_layout(env),
        check_factory_presets(&env.factory_preset_dirs),
        check_voice_presets(&env.voice_preset_dirs),
        check_settings(&env.settings_path),
        check_output_calibrations(&env.settings_path),
        check_output_chain(),
        check_input_chain(),
    ];
    #[cfg(target_os = "linux")]
    {
        checks.push(Check::skip("apo_registration", "Windows 11 only"));
        checks.extend(check_installed_files(env));
        checks.push(check_runtime_dir(&env.runtime_dir));
        checks.push(check_pipewire(env.xdg_runtime_dir.as_deref()));
        checks.push(check_dbus(env.dbus_address.as_deref()));
    }
    #[cfg(windows)]
    {
        let service = env.probe_audio.then(crate::win::audio::service);
        checks.push(check_windows_audio(service.as_ref()));
        let running = matches!(service, Some(crate::win::audio::Service::Running));
        // The sound mode, resolved on the facts the engine would read (the selector design §7.8):
        // the endpoints, the driver's devnodes and CrossFX's registry keys, read only. The input
        // check needs the capture probe for the microphone the settings select.
        let (chosen_input, input_enabled, pc_sound_in_mic) = chosen_audio_input(&env.settings_path);
        let (input_device, ranking) = chosen_input_device(&env.settings_path);
        let probe = running.then(|| {
            crossfx_audio::ModeProbe::read_for_input(Some(&input_device), ranking)
                .map_err(|err| err.to_string())
        });
        let mode = ModeCheck::of(probe, &chosen_audio_mode(&env.settings_path));
        checks.push(check_virtual_device(env.probe_audio, &mode));
        checks.push(check_audio_mode(env.probe_audio, &mode));
        checks.push(check_audio_input(
            env.probe_audio,
            &mode,
            &chosen_input,
            input_enabled,
            pc_sound_in_mic,
        ));
        // Right after `audio_mode` (rev 4 R4-D42): the APO's registration, registry-only.
        let registration = (running && crossfx_core::apo::APO_SHIPPED)
            .then(crate::win::apo_state::read_registration);
        checks.push(check_apo_registration(
            env.probe_audio,
            running,
            registration,
        ));
        // The driver's checks, in the one order (K14): the FxSound driver, the original FxSound,
        // the third-party notices the installed tree must carry (the driver design §4.10).
        checks.push(check_fxsound_driver(env.probe_audio, &mode));
        let original = env
            .probe_audio
            .then(crossfx_audio::wasapi_guard::original_fxsound_running);
        checks.push(check_original_fxsound(original));
        checks.push(check_third_party_notices(&env.exe, &mode));
        let levels = running.then(|| crossfx_audio::output_levels().map_err(|err| err.to_string()));
        checks.push(check_output_levels(levels));
        let effects =
            running.then(|| crossfx_audio::device_effects().map_err(|err| err.to_string()));
        checks.push(check_device_effects(effects));
        let session_meters =
            running.then(|| crossfx_audio::session_meters().map_err(|err| err.to_string()));
        checks.push(check_session_meters(session_meters));
        checks.push(check_control_pipe(env.control_pipe.as_deref()));
    }
    checks.push(check_browser_server(&env.browser));
    Report::new(checks)
}

/// The Windows audio service, as the service manager reports it; `None` when it was not asked.
#[cfg(windows)]
fn check_windows_audio(service: Option<&crate::win::audio::Service>) -> Check {
    use crate::win::audio::Service;
    const NAME: &str = "windows_audio";
    match service {
        None => Check::skip(NAME, "not probed"),
        Some(Service::Running) => Check::ok(NAME, "Audiosrv is running"),
        Some(Service::NotRunning(state)) => Check::fail(
            NAME,
            format!("Audiosrv is {state}; CrossFX has no sound to process without it"),
        ),
        Some(Service::Missing) => Check::skip(NAME, "this Windows has no audio service"),
        Some(Service::Unknown(why)) => Check::fail(NAME, format!("Audiosrv: {why}")),
    }
}

/// The sound mode as `--self-test` reads it (the selector design §7.8): resolved on the facts the
/// engine would read, with the virtual playback devices each entry would stand on.
#[cfg(windows)]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum ModeCheck {
    /// Not read: not probed, or the audio service does not run.
    NotRead,
    /// The playback endpoints could not be listed.
    Unreadable(String),
    /// Read and resolved.
    Read {
        resolution: crossfx_core::audio_mode::Resolution,
        /// The virtual playback devices, each with the entry it serves.
        devices: Vec<(String, crossfx_core::audio_mode::Entry)>,
        /// Every active playback device, by name.
        playback: Vec<String>,
        /// The capture APO facts for the selected microphone.
        microphone: crossfx_audio::MicrophoneProbe,
    },
}

#[cfg(windows)]
impl ModeCheck {
    /// `probe` (`None` when not read) resolved for the choice `chosen`.
    fn of(
        probe: Option<Result<crossfx_audio::ModeProbe, String>>,
        chosen: &crossfx_core::AudioMode,
    ) -> Self {
        match probe {
            None => Self::NotRead,
            Some(Err(why)) => Self::Unreadable(why),
            Some(Ok(probe)) => Self::Read {
                resolution: crossfx_core::audio_mode::resolve(chosen, &probe.facts),
                devices: probe.devices,
                playback: probe.playback,
                microphone: probe.microphone,
            },
        }
    }
}

/// The sound mode the settings file chooses, read only: `auto` for a file that is not there or
/// does not parse, whose own check says so.
#[cfg(windows)]
fn chosen_audio_mode(path: &Path) -> crossfx_core::AudioMode {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<Settings>(&text).ok())
        .map(|settings| settings.audio_mode)
        .unwrap_or_default()
}

/// The audio input choice and the settings it depends on, read only: defaults for a file that is
/// not there or does not parse (whose own check says so).
#[cfg(windows)]
fn chosen_audio_input(path: &Path) -> (crossfx_core::AudioInputMode, bool, bool) {
    let settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<Settings>(&text).ok())
        .unwrap_or_default();
    (
        settings.audio_input_mode,
        settings.input_enabled,
        settings.pc_sound_in_mic,
    )
}

/// The input device the settings file selects, and how it ranks the input devices, read only
/// (empty when absent or unparsable).
#[cfg(windows)]
fn chosen_input_device(path: &Path) -> (String, Vec<String>) {
    let input = crossfx_core::DeviceDirection::Input;
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<Settings>(&text).ok())
        .map(|settings| {
            (
                settings.device_name(input).to_owned(),
                crate::priority::ranking(&settings, input),
            )
        })
        .unwrap_or_default()
}

/// The input resolution `--self-test` summarizes for the chosen input mode on the probe's facts.
#[cfg(windows)]
fn self_test_input_facts(
    resolution: &crossfx_core::audio_mode::Resolution,
    microphone: &crossfx_audio::MicrophoneProbe,
    input_enabled: bool,
    pc_sound_in_mic: bool,
) -> crossfx_core::audio_mode::InputFacts {
    use crossfx_core::audio_mode::{InputFacts, Reason};
    let facts = &resolution.facts;
    let apo = facts.apo;
    let output_cable = resolution.effective == Some(crossfx_core::audio_mode::Entry::Cable);
    let cable_installed = facts.cable && facts.microphone_cables >= 1;
    let free_cables = if output_cable {
        facts.microphone_cables.saturating_sub(1)
    } else {
        facts.microphone_cables
    };
    let cable_free = cable_installed && free_cables >= 1;
    let output_claims_cable = output_cable && cable_installed && free_cables == 0;
    let output_apo = resolution.effective == Some(crossfx_core::audio_mode::Entry::Apo)
        || (resolution.chosen.chosen() == crossfx_core::AudioMode::Apo
            && match apo.reason() {
                Some(Reason::RestartPending) => true,
                Some(Reason::ApoNotSetUp) => !apo.removed_by_user,
                _ => false,
            });
    InputFacts {
        cable_installed,
        cable_free,
        output_claims_cable,
        cable_in_use: false,
        output_apo,
        windows_11: microphone.windows_11,
        arm64: microphone.arm64,
        installed: microphone.installed,
        smart_app_control: microphone.smart_app_control,
        outside_console: microphone.outside_console,
        mic_apo: crossfx_core::apo::MIC_APO,
        input_enabled,
        selected: microphone.selected,
        pc_sound_in_mic,
        restart_pending: microphone.restart_pending,
        load_failed: microphone.load_failed,
        capture_registered: microphone.capture_registered,
        capture_pending: microphone.capture_pending,
    }
}

/// The microphone's audio input (1.2.1): its resolution on the probe's facts, as `--status`
/// writes it (`apo (auto)`, `none (apo), state: not_set_up`).
#[cfg(windows)]
fn check_audio_input(
    probed: bool,
    mode: &ModeCheck,
    chosen: &crossfx_core::AudioInputMode,
    input_enabled: bool,
    pc_sound_in_mic: bool,
) -> Check {
    const NAME: &str = "audio_input";
    match mode {
        ModeCheck::NotRead if probed => Check::skip(
            NAME,
            "without the audio service there is nothing to choose from",
        ),
        ModeCheck::NotRead => Check::skip(NAME, "not probed"),
        ModeCheck::Unreadable(_) => Check::skip(NAME, "the playback devices cannot be listed"),
        ModeCheck::Read {
            resolution,
            microphone,
            ..
        } => {
            let facts =
                self_test_input_facts(resolution, microphone, input_enabled, pc_sound_in_mic);
            let input = crossfx_core::audio_mode::resolve_input(chosen, &facts);
            let line = crate::commands::AudioInputStatus::of(&input).line();
            Check::ok(NAME, line)
        }
    }
}

/// The virtual playback device the effective sound mode stands on (mode-aware, the selector design
/// §7.8): the FxSound driver's device or a cable's, by the engine's own classification. With no
/// mode at all, the failure names the playback devices there are and the remedy: VB-CABLE, and the
/// FxSound driver where CrossFX's setup can install it.
#[cfg(windows)]
fn check_virtual_device(probed: bool, mode: &ModeCheck) -> Check {
    const NAME: &str = "virtual_device";
    match mode {
        ModeCheck::NotRead if probed => {
            Check::skip(NAME, "without the audio service there is nothing to list")
        }
        ModeCheck::NotRead => Check::skip(NAME, "not probed"),
        ModeCheck::Unreadable(why) => Check::fail(
            NAME,
            format!("the playback devices cannot be listed: {why}"),
        ),
        ModeCheck::Read {
            resolution,
            devices,
            playback,
            ..
        } => match resolution.effective {
            Some(entry) => match devices.iter().find(|(_, serves)| *serves == entry) {
                Some((device, _)) => Check::ok(NAME, format!("{device} ({entry})")),
                None => Check::ok(NAME, entry.key()),
            },
            None => {
                let among = if playback.is_empty() {
                    "none".to_owned()
                } else {
                    playback.join(", ")
                };
                // FxSound.exe running is checked directly, as the window does (1.2.1).
                let original_running = crossfx_audio::wasapi_guard::original_fxsound_running();
                let remedy =
                    if crossfx_ui::modes::e3_offers_the_driver(&resolution.facts, original_running)
                    {
                        format!(
                            "add the FxSound driver with CrossFX's setup ({}), or install VB-CABLE \
                         ({}) or another virtual cable",
                            crossfx_ui::state::CROSSFX_RELEASES_PAGE,
                            crossfx_ui::state::VB_CABLE_PAGE,
                        )
                    } else {
                        format!(
                            "install VB-CABLE ({}) or another virtual cable",
                            crossfx_ui::state::VB_CABLE_PAGE,
                        )
                    };
                Check::fail(
                    NAME,
                    format!("no virtual playback device among {among}: {remedy}"),
                )
            }
        },
    }
}

/// The sound mode (the selector design §7.8): the entry CrossFX runs and the choice, as the text
/// `--status` writes it (`fxsound-crossfx (auto)`, `cable (apo), unavailable: in_development`).
/// Fails where no mode can run, which `virtual_device` explains.
#[cfg(windows)]
fn check_audio_mode(probed: bool, mode: &ModeCheck) -> Check {
    const NAME: &str = "audio_mode";
    match mode {
        ModeCheck::NotRead if probed => Check::skip(
            NAME,
            "without the audio service there is nothing to choose from",
        ),
        ModeCheck::NotRead => Check::skip(NAME, "not probed"),
        ModeCheck::Unreadable(_) => Check::skip(NAME, "the playback devices cannot be listed"),
        ModeCheck::Read { resolution, .. } => {
            let line = crate::commands::AudioModeStatus::of(resolution, false).line();
            if resolution.effective.is_some() {
                Check::ok(NAME, line)
            } else {
                Check::fail(
                    NAME,
                    format!("{line}: no FxSound driver works and no virtual cable is installed"),
                )
            }
        }
    }
}

/// The APO's registration (rev 4 R4-D42): registry-only; `ok "not set up"` while nothing is
/// registered, a failure only for an inconsistent or broken registration that should be present.
#[cfg(windows)]
fn check_apo_registration(
    probed: bool,
    service_running: bool,
    registration: Option<Result<crate::win::apo_state::ApoRegistration, u32>>,
) -> Check {
    const NAME: &str = "apo_registration";
    if !crossfx_core::apo::APO_SHIPPED {
        return Check::skip(NAME, "the APO is not in this build");
    }
    if !probed {
        return Check::skip(NAME, "not probed");
    }
    if !service_running {
        return Check::skip(NAME, "without the audio service there is nothing to list");
    }
    match registration {
        None => Check::skip(NAME, "not probed"),
        Some(Err(code)) => Check::fail(
            NAME,
            format!("the registration could not be read (Win32 error {code})"),
        ),
        Some(Ok(registration)) => {
            if registration.capture_listed_broken() {
                let mut missing = Vec::new();
                if !registration.capture_com_class {
                    missing.push("the capture COM class is missing");
                }
                if !registration.capture_audio_engine {
                    missing.push("the capture AudioEngine entry is missing");
                }
                if !registration.capture_dll_present {
                    missing.push("the capture DLL registration is missing");
                }
                if registration.capture_listed_with_context < registration.capture_listed_endpoints
                {
                    missing.push("a microphone's context key is missing");
                }
                return Check::fail(
                    NAME,
                    format!(
                        "capture effect listed on {} microphone(s) but {}",
                        registration.capture_listed_endpoints,
                        missing.join(", ")
                    ),
                );
            }
            if registration.capture_com_without_endpoint() {
                return Check::fail(
                    NAME,
                    "capture COM registration exists but no microphone lists CrossFX's microphone effect",
                );
            }
            // A broken render effect is said before a sound microphone effect can answer for both.
            if registration.listed_endpoints > 0
                && !registration.registered()
                && !registration.pending_removal
            {
                let mut missing = Vec::new();
                if !registration.com_class {
                    missing.push("the COM class is missing");
                }
                if !registration.audio_engine {
                    missing.push("the AudioEngine entry is missing");
                }
                if !registration.dll_present {
                    missing.push("the DLL is missing");
                }
                if registration.listed_with_context == 0 {
                    missing.push("the context key is missing");
                }
                if !missing.is_empty() {
                    return Check::fail(
                        NAME,
                        format!(
                            "listed on {} endpoint(s) but {}",
                            registration.listed_endpoints,
                            missing.join(", ")
                        ),
                    );
                }
            }
            if registration.state_registered
                && registration.listed_endpoints == 0
                && !registration.pending_removal
            {
                return Check::fail(
                    NAME,
                    "EngineState says registered but no endpoint lists CrossFX's effect",
                );
            }
            if registration.registered() || registration.capture_registered() {
                let count = if registration.registered() {
                    registration.listed_endpoints
                } else {
                    registration.capture_listed_endpoints
                };
                let mut detail = format!("registered on {count} endpoint(s)");
                if registration.capture_listed_endpoints > 0 {
                    let names = if registration.capture_names.is_empty() {
                        "unknown microphone".to_owned()
                    } else {
                        registration.capture_names.join(", ")
                    };
                    detail.push_str(&format!("; microphone: {names}"));
                }
                return Check::ok(NAME, detail);
            }
            if registration.pending_removal {
                return Check::ok(NAME, "removal pending until Windows restarts");
            }
            if registration.not_set_up() {
                return Check::ok(NAME, "not set up");
            }
            if registration.com_class || registration.audio_engine || registration.dll_present {
                return Check::fail(
                    NAME,
                    "COM registration exists but no endpoint lists CrossFX's effect",
                );
            }
            Check::ok(NAME, "not set up")
        }
    }
}

/// The FxSound driver (the driver design §4.10): the one CrossFX's setup installed where it is
/// there, else another program's, as `--status`'s `fxsound_driver` says it. Fails only where
/// CrossFX's record says its setup installed the driver and it is gone or broken; a driver nobody
/// asked for, or another program's in trouble, is a skip with its state.
#[cfg(windows)]
fn check_fxsound_driver(probed: bool, mode: &ModeCheck) -> Check {
    use crossfx_core::audio_mode::Reason;
    const NAME: &str = "fxsound_driver";
    let resolution = match mode {
        ModeCheck::NotRead if probed => {
            return Check::skip(NAME, "without the audio service there is nothing to list");
        }
        ModeCheck::NotRead => return Check::skip(NAME, "not probed"),
        ModeCheck::Unreadable(_) => {
            return Check::skip(NAME, "the playback devices cannot be listed");
        }
        ModeCheck::Read { resolution, .. } => resolution,
    };
    let facts = &resolution.facts;
    let driver = crate::commands::FxsoundDriverStatus::of(facts);
    let line = driver.line();
    let ours = &facts.crossfx_driver;
    match ours.reason() {
        // CrossFX's own works, or waits for the restart its install asked for.
        None => Check::ok(NAME, line),
        Some(Reason::RestartPending) => Check::skip(
            NAME,
            format!("{line}: starts after the Windows restart its install asked for"),
        ),
        // CrossFX's record has it, and it is gone or does not work.
        Some(reason) if ours.recorded => Check::fail(
            NAME,
            format!(
                "{line}: CrossFX's setup installed the FxSound driver and it is {}; run CrossFX's \
                 setup again ({})",
                reason.code(),
                crossfx_ui::state::CROSSFX_RELEASES_PAGE
            ),
        ),
        // Another program's, or none: nothing CrossFX installed is missing.
        Some(_) if driver.present && driver.problem.is_none() => Check::ok(NAME, line),
        Some(_) if driver.present => Check::skip(
            NAME,
            format!("{line}: another program's FxSound driver; CrossFX does not change it"),
        ),
        Some(reason) => Check::skip(NAME, format!("none ({})", reason.code())),
    }
}

/// The original FxSound (the driver design §4.10): whether it runs, by its process's name (the
/// engine's own detection), read only. CrossFX's lanes stand aside while it does.
#[cfg(windows)]
fn check_original_fxsound(running: Option<bool>) -> Check {
    const NAME: &str = "original_fxsound";
    match running {
        None => Check::skip(NAME, "not probed"),
        Some(false) => Check::ok(NAME, "not running"),
        Some(true) => Check::ok(NAME, "running: CrossFX stands aside"),
    }
}

/// The marks each of the driver's notices must carry (T-S5): the file, beside `crossfx.exe`, and
/// the words any one of which must be in it (compared without regard to case).
#[cfg(windows)]
const DRIVER_NOTICES: [(&str, &[&str]); 4] = [
    (
        r"drivers\fxvad\LICENSE",
        &["GNU AFFERO GENERAL PUBLIC LICENSE"],
    ),
    (
        r"drivers\fxvad\license.rtf",
        &["Limited Public License", "Ms-LPL"],
    ),
    (
        r"drivers\fxvad\NOTICE.txt",
        &["Copyright (C) 2021 FxSound LLC"],
    ),
    (
        r"drivers\fxvad\NOTICE.txt",
        &["Copyright (c) 1997-2000 Microsoft Corporation"],
    ),
];

/// The real outputs that are muted or at 0 % in Windows, by name: the first thing to look at where
/// there is no sound. Never a failure.
#[cfg(windows)]
fn check_output_levels(levels: Option<Result<Vec<crossfx_audio::OutputLevels>, String>>) -> Check {
    use crossfx_core::silent_output::Why;
    const NAME: &str = "output_levels";
    let levels = match levels {
        None => return Check::skip(NAME, "not read"),
        Some(Err(why)) => return Check::skip(NAME, why),
        Some(Ok(levels)) => levels,
    };
    let silent: Vec<String> = levels
        .iter()
        .filter(|output| !output.is_virtual)
        .filter_map(|output| {
            let why = match output.levels?.silent()? {
                Why::Muted => "muted",
                Why::Zero => "at 0 %",
            };
            Some(format!("{} is {why} in Windows", output.label))
        })
        .collect();
    if silent.is_empty() {
        Check::ok(NAME, "no real output is known to be muted or at 0 %")
    } else {
        Check::ok(NAME, silent.join("; "))
    }
}

/// Whether the playback sessions' meters can be read, for presets by application (item 3.6,
/// design S §6.2): one line of `--self-test`. Never a failure when not probed; fails only when
/// the default output endpoint's sessions cannot be listed.
#[cfg(windows)]
fn check_session_meters(probe: Option<Result<bool, String>>) -> Check {
    const NAME: &str = "session_meters";
    match probe {
        None => Check::skip(NAME, "not probed"),
        Some(Ok(true)) => Check::ok(NAME, "session meters can be read"),
        Some(Ok(false)) => Check::fail(NAME, "session meters cannot be read"),
        Some(Err(why)) => Check::skip(NAME, why),
    }
}

/// The effects Windows and the devices' makers apply ([`crossfx_core::enhancers`]): what is known of
/// each device. Never a failure.
#[cfg(windows)]
fn check_device_effects(
    effects: Option<Result<crossfx_core::enhancers::EffectFacts, String>>,
) -> Check {
    const NAME: &str = "device_effects";
    let facts = match effects {
        None => return Check::skip(NAME, "not read"),
        Some(Err(why)) => return Check::skip(NAME, why),
        Some(Ok(facts)) => facts,
    };
    let outputs = facts.outputs.iter().map(|output| {
        let mut known = Vec::new();
        if let Some(spatial) = output.spatial {
            known.push(format!("spatial sound {}", spatial.key()));
        }
        known.extend(
            output
                .kinds
                .iter()
                .flatten()
                .map(|kind| kind.key().to_owned()),
        );
        known.extend(output.products.iter().cloned());
        (&output.label, known)
    });
    let microphones = facts.microphones.iter().map(|microphone| {
        let clarity = microphone
            .voice_clarity
            .map(|clarity| format!("Voice Clarity {}", clarity.key()));
        (&microphone.label, clarity.into_iter().collect())
    });
    let devices: Vec<String> = outputs
        .chain(microphones)
        .filter(|(_, known)| !known.is_empty())
        .map(|(label, known)| format!("{label}: {}", known.join(", ")))
        .collect();
    if devices.is_empty() {
        Check::ok(NAME, "nothing known")
    } else {
        Check::ok(NAME, devices.join("; "))
    }
}

/// The third-party notices an installed copy carries beside `crossfx.exe` (the driver design
/// §4.10, T-S5): CrossFX's own `LICENSE` and `THIRD-PARTY-NOTICES.txt`, and in an installer that
/// carried the FxSound driver (`FxvadBundled = 1`) its `drivers\fxvad\LICENSE` (the GNU AGPL),
/// `license.rtf` (an RTF naming the Microsoft Limited Public License) and `NOTICE.txt` (both
/// copyright lines). Skipped for the `.zip` and any copy that is not the installed one — a source
/// tree's `target` among them —, which carry no driver.
#[cfg(windows)]
fn check_third_party_notices(exe: &Path, mode: &ModeCheck) -> Check {
    use crossfx_core::audio_mode::Edition;
    const NAME: &str = "third_party_notices";
    let ModeCheck::Read { resolution, .. } = mode else {
        return Check::skip(NAME, "the installation was not read");
    };
    let facts = &resolution.facts.crossfx_driver;
    if facts.edition == Edition::Zip {
        return Check::skip(
            NAME,
            "not an installed copy of setup.exe or the .msi: no driver, no driver notices",
        );
    }
    let Some(dir) = exe.parent() else {
        return Check::fail(NAME, "the program's folder cannot be named");
    };
    let mut missing = Vec::new();
    for name in ["LICENSE", "THIRD-PARTY-NOTICES.txt"] {
        if !dir.join(name).is_file() {
            missing.push(name.to_owned());
        }
    }
    if facts.bundled {
        for (name, marks) in DRIVER_NOTICES {
            let text = std::fs::read(dir.join(name))
                .map(|bytes| String::from_utf8_lossy(&bytes).to_lowercase())
                .ok();
            let carries = text.as_deref().is_some_and(|text| {
                marks.iter().any(|mark| text.contains(&mark.to_lowercase()))
                    && (!name.ends_with(".rtf") || text.starts_with(r"{\rtf"))
            });
            if !carries && !missing.iter().any(|m| m.starts_with(name)) {
                missing.push(match text {
                    None => name.to_owned(),
                    Some(_) => format!("{name} (without {})", marks.join(" or ")),
                });
            }
        }
    }
    if missing.is_empty() {
        Check::ok(
            NAME,
            if facts.bundled {
                "CrossFX's and the FxSound driver's licences and notices"
            } else {
                "CrossFX's licences and notices; this installer carried no driver"
            },
        )
    } else {
        Check::fail(
            NAME,
            format!("missing from {}: {}", dir.display(), missing.join(", ")),
        )
    }
}

/// The control pipe: in use, or creatable — a probe instance of the same access control, under a
/// name of its own, made and let go at once.
///
/// A name in use is all this sees of a pipe in use. No connection is made to it, which a running
/// CrossFX would have to answer, and only a connection reads a pipe's owner and label
/// (`win::pipe`'s "Who may connect"): so a program that took the name first — and keeps CrossFX
/// from starting while it holds it — looks here as CrossFX does, and the check says what it found
/// and how to tell the two apart, never that CrossFX is running.
#[cfg(windows)]
fn check_control_pipe(pipe: Option<&Path>) -> Check {
    use crate::win::pipe;
    const NAME: &str = "control_pipe";
    let Some(pipe) = pipe else {
        return Check::fail(
            NAME,
            "the user's SID cannot be read, so the pipe has no name",
        );
    };
    if pipe::exists(pipe) {
        return Check::ok(
            NAME,
            format!(
                "{} (in use: CrossFX's if `crossfx --status` answers; if it is refused or stays \
                 busy, another program or a CrossFX that hangs has it. CrossFX cannot start \
                 while another program holds it)",
                pipe.display()
            ),
        );
    }
    let probe = PathBuf::from(format!(
        "{}-self-test-{}",
        pipe.display(),
        std::process::id()
    ));
    match pipe::PipeListener::bind(&probe) {
        Ok(listener) => {
            drop(listener);
            Check::ok(NAME, format!("{} (free)", pipe.display()))
        }
        Err(err) => Check::fail(NAME, format!("{} cannot be created: {err}", pipe.display())),
    }
}

/// The browser script's server (item 3.10, design §5.4): the running instance's listening state,
/// or which of the four ports are free. A port another program holds is no failure while one is
/// free; all four held is, since no script could reach CrossFX then.
fn check_browser_server(probe: &BrowserProbe) -> Check {
    const NAME: &str = "browser_server";
    match probe {
        BrowserProbe::Skip => Check::skip(NAME, "not probed"),
        BrowserProbe::Instance(Some(address)) => Check::ok(NAME, format!("listening on {address}")),
        BrowserProbe::Instance(None) => Check::ok(
            NAME,
            "not listening (it listens once a speed mode is chosen or a browser script was seen)",
        ),
        BrowserProbe::Connect(ports) => {
            let (held, free): (Vec<u16>, Vec<u16>) = ports.iter().partition(|&&port| {
                std::net::TcpStream::connect_timeout(
                    &std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port)),
                    std::time::Duration::from_millis(300),
                )
                .is_ok()
            });
            let list = |ports: &[u16]| {
                if ports.is_empty() {
                    "none".to_owned()
                } else {
                    ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            };
            Check::ok(
                NAME,
                format!(
                    "a CrossFX runs (`crossfx --status` says the port it listens on, if any): \
                     ports {} in use, {} not in use (not bound, so as not to take one from it)",
                    list(&held),
                    list(&free)
                ),
            )
        }
        BrowserProbe::Ports(ports) => {
            let (free, held): (Vec<u16>, Vec<u16>) = ports.iter().partition(|&&port| {
                std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok()
            });
            let list = |ports: &[u16]| {
                ports
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let detail = match (free.is_empty(), held.is_empty()) {
                (_, true) => format!("ports {} free", list(&free)),
                (false, false) => format!(
                    "ports {} free; {} in use (by a running CrossFX or another program)",
                    list(&free),
                    list(&held)
                ),
                (true, false) => {
                    return Check::fail(
                        NAME,
                        format!(
                            "ports {} all in use: a running CrossFX holds one, and if none runs \
                             the browser script cannot reach CrossFX",
                            list(&held)
                        ),
                    );
                }
            };
            Check::ok(NAME, detail)
        }
    }
}

fn check_layout(env: &Environment) -> Check {
    match &env.layout {
        Layout::Installed { prefix } => Check::ok(
            "install_prefix",
            format!("{} ({})", prefix.display(), env.exe.display()),
        ),
        Layout::SourceTree { root } => Check::ok(
            "install_prefix",
            format!("source tree {} ({})", root.display(), env.exe.display()),
        ),
    }
}

/// The files in `dir` with extension `ext` (any case), sorted; `Ok(empty)` for a directory that
/// does not exist, which is the normal state of all but one of the places a preset may be.
fn files_with_extension(dir: &Path, ext: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
        .collect();
    files.sort();
    Ok(files)
}

/// "3 parsed; 1 does not: a.fac: why" or the like, for a list of parse results.
fn parse_failures(bad: &[String]) -> String {
    match bad {
        [] => String::new(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} (and {} more)", rest.len()),
    }
}

/// Every factory directory the `.fac` store searches, every `.fac` in them parsed.
fn check_factory_presets(dirs: &[PathBuf]) -> Check {
    const NAME: &str = "factory_presets";
    let mut parsed = 0;
    let mut bad = Vec::new();
    let mut found_in = Vec::new();
    for dir in dirs {
        let files = match files_with_extension(dir, "fac") {
            Ok(files) => files,
            Err(err) => return Check::fail(NAME, format!("{}: {err}", dir.display())),
        };
        if files.is_empty() {
            continue;
        }
        found_in.push(format!("{} ({})", dir.display(), files.len()));
        for file in files {
            match crossfx_preset::load(&file) {
                Ok(_) => parsed += 1,
                Err(err) => bad.push(format!("{}: {err}", file.display())),
            }
        }
    }
    if !bad.is_empty() {
        Check::fail(
            NAME,
            format!(
                "{} of {} do not parse: {}",
                bad.len(),
                parsed + bad.len(),
                parse_failures(&bad)
            ),
        )
    } else if parsed == 0 {
        Check::fail(NAME, format!("no .fac presets in {}", list(dirs)))
    } else {
        Check::ok(
            NAME,
            format!("{parsed} parsed from {}", found_in.join(", ")),
        )
    }
}

/// The voice presets, from the first directory that has any — the one `InputPreset::load_shipped`
/// takes — every one of them parsed.
fn check_voice_presets(dirs: &[PathBuf]) -> Check {
    const NAME: &str = "voice_presets";
    for dir in dirs {
        let files = match files_with_extension(dir, "toml") {
            Ok(files) => files,
            Err(err) => return Check::fail(NAME, format!("{}: {err}", dir.display())),
        };
        if files.is_empty() {
            continue;
        }
        let total = files.len();
        let bad: Vec<String> = files
            .iter()
            .filter_map(|file| InputPreset::load(file).err().map(|err| format!("{err}")))
            .collect();
        return if bad.is_empty() {
            Check::ok(NAME, format!("{total} parsed from {}", dir.display()))
        } else {
            Check::fail(
                NAME,
                format!(
                    "{} of {total} do not parse: {}",
                    bad.len(),
                    parse_failures(&bad)
                ),
            )
        };
    }
    Check::fail(NAME, format!("no voice presets in {}", list(dirs)))
}

/// Parse the settings file without `Settings::load`, which would move a broken one aside.
fn check_settings(path: &Path) -> Check {
    const NAME: &str = "settings";
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Check::ok(
                NAME,
                format!("{} does not exist yet; the defaults apply", path.display()),
            );
        }
        // A directory is left where it is, and every save fails until someone removes it.
        // Windows (and Unix, for an unreadable directory) reports opening one as a denied
        // access, not `IsADirectory`, so ask the path too, as `Settings::load_from` does.
        // So is a file another program holds open on Windows (`crossfx_core::held`).
        Err(err)
            if err.kind() == io::ErrorKind::IsADirectory
                || path.is_dir()
                || crossfx_core::held::is_held(&err) =>
        {
            return Check::fail(NAME, format!("{}: {err}", path.display()));
        }
        Err(err) => {
            return Check::fail(
                NAME,
                format!(
                    "{}: {err}; CrossFX will move it aside as {} and start from the defaults",
                    path.display(),
                    Settings::next_bad_path(path).display()
                ),
            );
        }
    };
    match toml::from_str::<Settings>(&text) {
        Ok(_) => Check::ok(NAME, path.display().to_string()),
        Err(err) => {
            let line = err
                .span()
                .map(|span| text[..span.start.min(text.len())].lines().count().max(1));
            let at = line.map_or_else(String::new, |line| format!(" line {line}:"));
            Check::fail(
                NAME,
                format!(
                    "{}:{at} {}; CrossFX will move it aside as {} and start from the defaults",
                    path.display(),
                    err.message(),
                    Settings::next_bad_path(path).display()
                ),
            )
        }
    }
}

/// The output calibrations of the settings file (AGENTS.md 3.13, design §5.6): every entry's
/// parts can be read, and every profile switched on is stable and raises no frequency at 44.1, 48,
/// 96 and 192 kHz. Nothing is played. Skipped when the file cannot be read or does not parse: the
/// settings check says so.
fn check_output_calibrations(path: &Path) -> Check {
    const NAME: &str = "output_calibration";
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Check::ok(NAME, "none"),
        Err(_) => return Check::skip(NAME, "the settings could not be read"),
    };
    let Ok(settings) = toml::from_str::<Settings>(&text) else {
        return Check::skip(NAME, "the settings could not be read");
    };
    output_calibrations_check(&settings.output_calibrations)
}

fn output_calibrations_check(table: &[crossfx_core::calibration::OutputCalibration]) -> Check {
    const NAME: &str = "output_calibration";
    if table.is_empty() {
        return Check::ok(NAME, "none");
    }
    for entry in table {
        let name = if entry.name.is_empty() {
            &entry.device
        } else {
            &entry.name
        };
        if let Err(reason) = entry.speaker_spec() {
            return Check::fail(NAME, format!("{name}: the speakers part is off: {reason}"));
        }
        match entry.timing_spec() {
            Err(reason) => {
                return Check::fail(NAME, format!("{name}: the delay part is off: {reason}"));
            }
            Ok(Some(timing)) => {
                // Every delay within 0..=20 ms and inside the 4096-frame rings at 44.1–192 kHz.
                for rate in crossfx_dsp::correction::CHECKED_RATES {
                    for &delay in &timing.delays_ms {
                        let frames = (f64::from(delay) * rate / 1000.0).round();
                        if !crossfx_core::calibration::DELAY_MS.contains(&delay) || frames > 4096.0
                        {
                            return Check::fail(
                                NAME,
                                format!("{name}: the delay part is out of range at {rate} Hz"),
                            );
                        }
                    }
                }
            }
            Ok(None) => {}
        }
        match entry.room_spec() {
            Err(reason) => {
                return Check::fail(NAME, format!("{name}: the room part is off: {reason}"));
            }
            Ok(Some(room)) => {
                if let Err(reason) = crossfx_dsp::room::verify(&room) {
                    return Check::fail(NAME, format!("{name}: the room cuts: {reason}"));
                }
            }
            Ok(None) => {}
        }
        // Not what is wrong with it: a result of the hearing check is not for a report.
        match entry
            .hearing_spec()
            .map(|spec| spec.map(|spec| crossfx_dsp::side_eq::verify_hearing(&spec)))
        {
            Err(_) => return Check::fail(NAME, format!("{name}: the hearing part is off")),
            Ok(Some(Err(_))) => {
                return Check::fail(NAME, format!("{name}: the hearing part cannot be played"));
            }
            Ok(None | Some(Ok(()))) => {}
        }
        // Nor of the tuning by ear, which says as much of a person.
        for (part, name_of) in [
            (entry.sweep_part(), "sweep"),
            (entry.tone_part(), "tonal balance"),
        ] {
            if part.is_err() {
                return Check::fail(NAME, format!("{name}: the {name_of} is off"));
            }
        }
        if let Some(tuning) = entry.tuning_spec()
            && crossfx_dsp::correction::verify(&tuning).is_err()
        {
            return Check::fail(NAME, format!("{name}: the tuning by ear cannot be played"));
        }
        match entry.response_spec() {
            Err(reason) => {
                return Check::fail(
                    NAME,
                    format!("{name}: the full-range response is off: {reason}"),
                );
            }
            Ok(Some(response)) => {
                if let Err(reason) = crossfx_dsp::side_eq::verify_response(&response) {
                    return Check::fail(NAME, format!("{name}: the full-range response: {reason}"));
                }
            }
            Ok(None) => {}
        }
        match entry.profile_spec() {
            Err(reason) => {
                return Check::fail(
                    NAME,
                    format!("{name}: the headphone profile is off: {reason}"),
                );
            }
            Ok(Some(profile)) => {
                if let Err(reason) = crossfx_dsp::correction::verify(&profile) {
                    return Check::fail(NAME, format!("{name}: the headphone profile: {reason}"));
                }
            }
            Ok(None) => {}
        }
    }
    Check::ok(NAME, format!("{} device(s)", table.len()))
}

/// A deterministic test signal: a 440 Hz and a 3 kHz tone with a little noise, interleaved
/// stereo, the right channel a little quieter so the two are not identical.
fn test_signal(frames: usize, start: usize, out: &mut [f32]) {
    let mut seed = 0x2545_f491_u32.wrapping_add(start as u32);
    for (frame, pair) in out
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .take(frames)
        .enumerate()
    {
        let t = (start + frame) as f32 / RATE;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
        let tone = 0.25 * (std::f32::consts::TAU * 440.0 * t).sin()
            + 0.1 * (std::f32::consts::TAU * 3_000.0 * t).sin();
        let sample = tone + 0.02 * noise;
        pair[0] = sample;
        pair[1] = 0.8 * sample;
    }
}

/// Push [`TEST_FRAMES`] of the test signal through `process`, block by block. Returns the output
/// peak, or the frame at which a sample came out that was not finite.
fn run_offline(mut process: impl FnMut(&mut [f32])) -> Result<f32, usize> {
    let mut block = vec![0.0_f32; TEST_BLOCK * 2];
    let mut peak = 0.0_f32;
    let mut done = 0;
    while done < TEST_FRAMES {
        let frames = TEST_BLOCK.min(TEST_FRAMES - done);
        let buffer = &mut block[..frames * 2];
        test_signal(frames, done, buffer);
        process(buffer);
        if let Some(bad) = buffer.iter().position(|s| !s.is_finite()) {
            return Err(done + bad / 2);
        }
        peak = buffer.iter().fold(peak, |peak, s| peak.max(s.abs()));
        done += frames;
    }
    Ok(peak)
}

fn peak_dbfs(peak: f32) -> String {
    if peak > 0.0 {
        format!("{:.1} dBFS", 20.0 * peak.log10())
    } else {
        "silence".to_owned()
    }
}

/// The music chain, every effect and the equalizer engaged.
fn check_output_chain() -> Check {
    const NAME: &str = "output_chain";
    let mut engine = crossfx_dsp::Engine::new(RATE, TEST_BLOCK, 2);
    let mut params = DspParams {
        power: true,
        eq_on: true,
        ..DspParams::default()
    };
    for effect in crossfx_core::Effect::ALL {
        params.set_effect(effect, 0.5);
    }
    params.band_boost_db[0] = 3.0;
    params.band_boost_db[params.band_boost_db.len() / 2] = -3.0;
    engine.apply(&params);
    match run_offline(|buffer| engine.process(buffer, 2)) {
        Err(frame) => Check::fail(
            NAME,
            format!("a sample that is not finite at frame {frame}"),
        ),
        // Five effects at half and a boosted equalizer on two tones cannot come out silent; if
        // they did, the chain is broken in a way the finiteness check alone would pass.
        Ok(peak) if peak <= 0.0 => Check::fail(NAME, "the chain turned a signal into silence"),
        Ok(peak) => Check::ok(
            NAME,
            format!(
                "{TEST_FRAMES} frames at 48 kHz through the equalizer and five effects, peak {}",
                peak_dbfs(peak)
            ),
        ),
    }
}

/// The voice chain with RNNoise on, which is the part of the build most likely to be missing
/// something: the network weights are compiled in, and a chain that cannot run them says so here
/// rather than on the first call.
fn check_input_chain() -> Check {
    const NAME: &str = "input_chain";
    let mut engine = crossfx_dsp::InputEngine::new(RATE, TEST_BLOCK, 2);
    let level = crossfx_core::DenoiseLevel::Medium;
    let params = InputDspParams {
        power: true,
        rnnoise: true,
        denoise_level: level,
        denoise_control: level.control(),
        ..InputDspParams::default()
    };
    engine.apply(&params);
    match run_offline(|buffer| engine.process(buffer, 2)) {
        Err(frame) => Check::fail(
            NAME,
            format!("a sample that is not finite at frame {frame}"),
        ),
        Ok(_) if !engine.denoiser_running() => {
            Check::fail(NAME, "RNNoise was switched on at 48 kHz and did not run")
        }
        Ok(peak) => Check::ok(
            NAME,
            format!(
                "{TEST_FRAMES} frames at 48 kHz with RNNoise running, latency {} frames, peak {}",
                engine.latency_frames(),
                peak_dbfs(peak)
            ),
        ),
    }
}

/// Where a package puts the install-only files, relative to the prefix.
#[cfg(target_os = "linux")]
const DESKTOP_FILE: &str = "share/applications/io.github.blackixxce12.CrossFX.desktop";
#[cfg(target_os = "linux")]
const METAINFO: &str = "share/metainfo/io.github.blackixxce12.CrossFX.metainfo.xml";
#[cfg(target_os = "linux")]
const SYSTEMD_UNIT: &str = "lib/systemd/user/crossfx.service";
#[cfg(target_os = "linux")]
const DBUS_SERVICE: &str = "share/dbus-1/services/io.github.blackixxce12.CrossFX.service";
#[cfg(target_os = "linux")]
const MAN_DIR: &str = "share/man/man1";

/// The icons the tray asks the theme for by name, as a package installs them: the names are the
/// tray's own, so a renamed state is a missing icon here rather than a blank tray on a user's
/// panel.
#[cfg(target_os = "linux")]
fn status_icons() -> Vec<String> {
    [
        crate::tray::ICON_OFF,
        crate::tray::ICON_ON,
        crate::tray::ICON_PROCESSING,
    ]
    .iter()
    .map(|name| format!("share/icons/hicolor/scalable/status/{name}.svg"))
    .collect()
}

/// The application icon as every package installs it, under its one name, the application id,
/// which the desktop file's `Icon=` names and every notification is sent with: a PNG of each of
/// [`crate::icon::SIZES`], and the drawing as the scalable icon.
#[cfg(target_os = "linux")]
fn app_icons() -> Vec<String> {
    let id = crate::tray::APP_ID;
    crate::icon::SIZES
        .iter()
        .map(|size| format!("share/icons/hicolor/{size}x{size}/apps/{id}.png"))
        .chain([format!("share/icons/hicolor/scalable/apps/{id}.svg")])
        .collect()
}

/// The install-only files: under an install prefix, each one present (and, where it is text, what
/// it claims to be); from the source tree, `skip`.
#[cfg(target_os = "linux")]
fn check_installed_files(env: &Environment) -> Vec<Check> {
    let prefix = match &env.layout {
        Layout::Installed { prefix } => prefix,
        Layout::SourceTree { .. } => {
            return [
                "desktop_file",
                "app_icons",
                "status_icons",
                "systemd_unit",
                "dbus_service",
                "man_page",
                "metainfo",
            ]
            .into_iter()
            .map(|name| Check::skip(name, "installed by a package; not in the source tree"))
            .collect();
        }
    };
    vec![
        check_text_file(
            "desktop_file",
            &prefix.join(DESKTOP_FILE),
            "[Desktop Entry]",
        ),
        check_present("app_icons", prefix, &app_icons()),
        check_present("status_icons", prefix, &status_icons()),
        check_unit(&prefix.join(SYSTEMD_UNIT), &prefix.join("bin/crossfx")),
        check_dbus_service(&prefix.join(DBUS_SERVICE), &prefix.join("bin/crossfx")),
        check_man_page(&prefix.join(MAN_DIR)),
        check_text_file("metainfo", &prefix.join(METAINFO), "<component"),
    ]
}

/// Every file in `relative` exists under `prefix` and is not empty.
#[cfg(target_os = "linux")]
fn check_present(name: &'static str, prefix: &Path, relative: &[String]) -> Check {
    let missing: Vec<String> = relative
        .iter()
        .map(|file| prefix.join(file))
        .filter(|path| !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0))
        .map(|path| path.display().to_string())
        .collect();
    if missing.is_empty() {
        let dirs: Vec<String> = relative
            .iter()
            .filter_map(|file| Path::new(file).parent())
            .map(|dir| prefix.join(dir).display().to_string())
            .fold(Vec::new(), |mut dirs, dir| {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
                dirs
            });
        Check::ok(name, format!("{} in {}", relative.len(), dirs.join(", ")))
    } else {
        Check::fail(name, format!("missing: {}", missing.join(", ")))
    }
}

/// A text file that exists and contains `marker`.
#[cfg(target_os = "linux")]
fn check_text_file(name: &'static str, path: &Path, marker: &str) -> Check {
    match std::fs::read_to_string(path) {
        Ok(text) if text.contains(marker) => Check::ok(name, path.display().to_string()),
        Ok(_) => Check::fail(name, format!("{} has no {marker}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            Check::fail(name, format!("missing: {}", path.display()))
        }
        Err(err) => Check::fail(name, format!("{}: {err}", path.display())),
    }
}

/// The systemd user unit, and that it starts *this* binary: the unit ships naming
/// `/usr/bin/crossfx`, and an install anywhere else has to have rewritten it.
#[cfg(target_os = "linux")]
fn check_unit(path: &Path, binary: &Path) -> Check {
    const NAME: &str = "systemd_unit";
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Check::fail(NAME, format!("missing: {}", path.display()));
        }
        Err(err) => return Check::fail(NAME, format!("{}: {err}", path.display())),
    };
    let exec = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("ExecStart="))
        .and_then(|command| command.split_whitespace().next());
    match exec {
        Some(exec) if Path::new(exec) == binary => Check::ok(NAME, path.display().to_string()),
        Some(exec) => Check::fail(
            NAME,
            format!(
                "{} starts {exec}, not this binary ({})",
                path.display(),
                binary.display()
            ),
        ),
        None => Check::fail(NAME, format!("{} has no ExecStart", path.display())),
    }
}

/// The D-Bus activation file, which starts CrossFX for a call to [`crate::dbus::BUS_NAME`]: for
/// that name, handing the start to the user unit as the bus does where it is systemd's, and
/// starting *this* binary by its own `Exec=` where it is not — the file ships naming
/// `/usr/bin/crossfx`, as the unit does.
#[cfg(target_os = "linux")]
fn check_dbus_service(path: &Path, binary: &Path) -> Check {
    const NAME: &str = "dbus_service";
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Check::fail(NAME, format!("missing: {}", path.display()));
        }
        Err(err) => return Check::fail(NAME, format!("{}: {err}", path.display())),
    };
    let value = |key: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim())
        })
    };
    let at = path.display();
    let unit = SYSTEMD_UNIT.rsplit('/').next().unwrap_or(SYSTEMD_UNIT);
    if !text.lines().any(|line| line.trim() == "[D-BUS Service]") {
        return Check::fail(NAME, format!("{at} has no [D-BUS Service]"));
    }
    match (value("Name"), value("Exec"), value("SystemdService")) {
        (Some(name), _, _) if name != crate::dbus::BUS_NAME => Check::fail(
            NAME,
            format!("{at} is for {name}, not {}", crate::dbus::BUS_NAME),
        ),
        (None, _, _) => Check::fail(NAME, format!("{at} has no Name")),
        (_, None, _) => Check::fail(NAME, format!("{at} has no Exec")),
        (_, Some(exec), _)
            if exec
                .split_whitespace()
                .next()
                .is_none_or(|exec| Path::new(exec) != binary) =>
        {
            Check::fail(
                NAME,
                format!("{at} starts {exec}, not this binary ({})", binary.display()),
            )
        }
        (_, _, Some(systemd)) if systemd == unit => Check::ok(NAME, at.to_string()),
        (_, _, systemd) => Check::fail(
            NAME,
            format!(
                "{at} hands the start to {}, not {unit}",
                systemd.unwrap_or("no unit")
            ),
        ),
    }
}

/// `crossfx.1`, compressed or not — every distribution but the tarball compresses it (gzip for
/// Debian, Ubuntu and Arch, others may use zstd, xz or bzip2), so any `crossfx.1.<suffix>` counts.
///
/// A page that is not there is a failure even where the system chose that: the minimal images of
/// Ubuntu (dpkg `path-exclude`), Arch (pacman `NoExtract`) and Fedora (dnf `tsflags=nodocs`) drop
/// every manual page a package ships. The detail says so, because from inside such an image a
/// correct package and a package without its page look the same.
#[cfg(target_os = "linux")]
fn check_man_page(dir: &Path) -> Check {
    const NAME: &str = "man_page";
    let found = std::fs::read_dir(dir).ok().and_then(|entries| {
        entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name == "crossfx.1" || name.starts_with("crossfx.1."))
            })
    });
    match found {
        Some(path) => Check::ok(NAME, path.display().to_string()),
        None => Check::fail(
            NAME,
            format!(
                "missing: no crossfx.1 or crossfx.1.* in {} (a system set not to install manual \
                 pages — dpkg path-exclude, pacman NoExtract, dnf tsflags=nodocs, as container \
                 images are — has none)",
                dir.display()
            ),
        ),
    }
}

/// The size of `sockaddr_un::sun_path` on Linux, the terminating NUL included: a socket path of
/// this many bytes or more cannot be bound or connected to.
#[cfg(target_os = "linux")]
const SUN_PATH_LEN: usize = 108;

/// Who the kernel weighs a file's permissions for: the user id and the groups (the filesystem gid,
/// then the supplementary ones) that the group bits fall to.
#[cfg(any(target_os = "linux", test))]
struct Caller {
    uid: u32,
    groups: Vec<u32>,
}

#[cfg(target_os = "linux")]
impl Caller {
    /// This process: the uid `ipc::runtime_dir` names its fallback directory by, and the groups out
    /// of `/proc/self/status`; where that cannot be read, none (only the owner's bits and the
    /// others' are then weighed).
    fn this_process() -> Self {
        let groups = std::fs::read_to_string("/proc/self/status")
            .map(|status| groups_from_status(&status))
            .unwrap_or_default();
        Self {
            uid: crate::ipc::current_uid(),
            groups,
        }
    }
}

/// The filesystem gid and the supplementary groups out of the text of `/proc/self/status`
/// (`Gid:` is the real, effective, saved and filesystem ids, in that order; `Groups:` the rest).
#[cfg(any(target_os = "linux", test))]
fn groups_from_status(status: &str) -> Vec<u32> {
    let mut groups = Vec::new();
    for line in status.lines() {
        if let Some(ids) = line.strip_prefix("Gid:") {
            groups.extend(
                ids.split_whitespace()
                    .nth(3)
                    .and_then(|id| id.parse::<u32>().ok()),
            );
        } else if let Some(ids) = line.strip_prefix("Groups:") {
            groups.extend(
                ids.split_whitespace()
                    .filter_map(|id| id.parse::<u32>().ok()),
            );
        }
    }
    groups
}

/// Whether `caller` may make an entry in a directory of this owner, group and mode: root always;
/// anyone else by the one class of bits that is theirs (the owner's, else the group's, else the
/// others', as the kernel picks it, not the most generous of the three), and by write and search
/// both, which a new subdirectory takes.
#[cfg(any(target_os = "linux", test))]
fn may_create_in(owner: u32, group: u32, mode: u32, caller: &Caller) -> bool {
    if caller.uid == 0 {
        return true;
    }
    let bits = if caller.uid == owner {
        mode >> 6
    } else if caller.groups.contains(&group) {
        mode >> 3
    } else {
        mode
    };
    bits & 0o3 == 0o3
}

/// [`check_runtime_dir_as`] for this process.
#[cfg(target_os = "linux")]
fn check_runtime_dir(dir: &Path) -> Check {
    check_runtime_dir_as(dir, &Caller::this_process())
}

/// The directory the lock and the control socket go in: there already, a directory and one the
/// caller may set to `0700` as every start does (that is the owner's, or root's, to do), or
/// creatable because its parent is one the caller may write to, and shallow enough for the
/// socket's path to fit in a Unix socket address. Nothing is created here.
#[cfg(target_os = "linux")]
fn check_runtime_dir_as(dir: &Path, caller: &Caller) -> Check {
    const NAME: &str = "runtime_dir";
    // A deep `XDG_RUNTIME_DIR` — a CI scratch directory, a test harness's — gives a directory that
    // is perfectly usable for the lock and a control socket that cannot be claimed.
    let socket = dir.join(crate::ipc::SOCKET_NAME);
    let socket_len = socket.as_os_str().len();
    if socket_len >= SUN_PATH_LEN {
        return Check::fail(
            NAME,
            format!(
                "the control socket {} would be {socket_len} bytes long, and a Unix socket path \
                 has to be shorter than {SUN_PATH_LEN}",
                socket.display()
            ),
        );
    }
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => Check::fail(
            NAME,
            format!(
                "{} is a symlink, which CrossFX refuses to use",
                dir.display()
            ),
        ),
        // The start sets the directory to `0700`, which only its owner (or root) may do: one
        // another account made, in the shared `/tmp` fallback, stops the start with EPERM.
        Ok(meta) if meta.is_dir() && caller.uid != 0 && meta.uid() != caller.uid => Check::fail(
            NAME,
            format!(
                "{} belongs to another account (uid {}) and CrossFX (uid {}) cannot set its \
                 mode to 0700, as every start does",
                dir.display(),
                meta.uid(),
                caller.uid
            ),
        ),
        Ok(meta) if meta.is_dir() => Check::ok(NAME, dir.display().to_string()),
        Ok(_) => Check::fail(
            NAME,
            format!("{} exists and is not a directory", dir.display()),
        ),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            match dir.parent().map(std::fs::metadata) {
                Some(Ok(parent))
                    if parent.is_dir()
                        && may_create_in(parent.uid(), parent.gid(), parent.mode(), caller) =>
                {
                    Check::ok(NAME, format!("{} (created at start)", dir.display()))
                }
                Some(Ok(_)) => Check::fail(
                    NAME,
                    format!(
                        "{} cannot be created: its parent is not a directory this account \
                         (uid {}) may write to",
                        dir.display(),
                        caller.uid
                    ),
                ),
                _ => Check::fail(
                    NAME,
                    format!(
                        "{} cannot be created: its parent does not exist",
                        dir.display()
                    ),
                ),
            }
        }
        Err(err) => Check::fail(NAME, format!("{}: {err}", dir.display())),
    }
}

/// Whether something is listening on a Unix socket, by connecting and hanging up at once. Enough
/// to tell a live server from a socket file a crashed one left behind; nothing is said on it.
#[cfg(target_os = "linux")]
fn socket_answers(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {}
        Ok(_) => return Err(format!("{} is not a socket", path.display())),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    }
    std::os::unix::net::UnixStream::connect(path)
        .map(drop)
        .map_err(|err| format!("{}: nothing answers ({err})", path.display()))
}

/// PipeWire: preflight only. A socket that accepts a connection is all this asks. No protocol is
/// spoken and no node or stream is created; the connection is closed as soon as it is accepted.
#[cfg(target_os = "linux")]
fn check_pipewire(xdg_runtime_dir: Option<&Path>) -> Check {
    const NAME: &str = "pipewire";
    let Some(dir) = xdg_runtime_dir else {
        return Check::skip(NAME, "XDG_RUNTIME_DIR is not set");
    };
    let socket = dir.join("pipewire-0");
    if std::fs::symlink_metadata(&socket).is_err() {
        return Check::skip(NAME, format!("no {}", socket.display()));
    }
    match socket_answers(&socket) {
        Ok(()) => Check::ok(NAME, format!("{} answers", socket.display())),
        Err(why) => Check::fail(NAME, why),
    }
}

/// The session bus the tray, the notifications and the D-Bus interface use. A `unix:path=`
/// address is probed like PipeWire's socket; any other transport is reported as set and left
/// alone.
#[cfg(target_os = "linux")]
fn check_dbus(address: Option<&str>) -> Check {
    const NAME: &str = "dbus";
    let Some(address) = address else {
        return Check::skip(NAME, "DBUS_SESSION_BUS_ADDRESS is not set");
    };
    // `unix:path=/run/user/1000/bus[,guid=…]`, possibly one of several `;`-separated addresses.
    let path = address.split(';').find_map(|one| {
        one.strip_prefix("unix:")?
            .split(',')
            .find_map(|kv| kv.strip_prefix("path="))
            .map(PathBuf::from)
    });
    match path {
        Some(path) => match socket_answers(&path) {
            Ok(()) => Check::ok(NAME, format!("{} answers", path.display())),
            Err(why) => Check::fail(NAME, why),
        },
        None => Check::ok(NAME, format!("{address} (not probed)")),
    }
}

fn list(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .map(|dir| dir.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::Value;
    use std::fs;

    /// The repository's own presets, to install into a fake prefix.
    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/presets")
    }

    fn copy_dir(from: &Path, to: &Path, ext: &str) -> usize {
        fs::create_dir_all(to).expect("create");
        let mut copied = 0;
        for file in files_with_extension(from, ext).expect("read the assets") {
            fs::copy(&file, to.join(file.file_name().expect("a file name"))).expect("copy");
            copied += 1;
        }
        copied
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("a parent")).expect("create");
        fs::write(path, text).expect("write");
    }

    /// A complete installation under a fresh temporary prefix, as a package lays it out. Also
    /// what the command path's tests run the self-test against, so that none of them looks at
    /// this host's installation, PipeWire socket or session bus.
    pub(crate) fn installed() -> (tempfile::TempDir, Environment) {
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let prefix = tmp.path();
        let presets = installed_presets(prefix);
        for (dir, ext) in [
            ("Factsoft", "fac"),
            ("BonusPresets", "fac"),
            ("Input", "toml"),
        ] {
            assert!(copy_dir(&assets().join(dir), &presets.join(dir), ext) > 0);
        }
        #[cfg(target_os = "linux")]
        install_the_desktop_files(prefix);
        let env = Environment::for_prefix(prefix);
        (tmp, env)
    }

    /// What a Linux package installs beside the presets.
    #[cfg(target_os = "linux")]
    fn install_the_desktop_files(prefix: &Path) {
        write(
            &prefix.join(DESKTOP_FILE),
            "[Desktop Entry]\nExec=crossfx\n",
        );
        for icon in app_icons().iter().chain(&status_icons()) {
            write(&prefix.join(icon), "icon");
        }
        write(
            &prefix.join(SYSTEMD_UNIT),
            &format!(
                "[Service]\nExecStart={}/bin/crossfx --hide\n",
                prefix.display()
            ),
        );
        write(
            &prefix.join(DBUS_SERVICE),
            &format!(
                "[D-BUS Service]\nName=io.github.blackixxce12.CrossFX\nExec={}/bin/crossfx --hide\n\
                 SystemdService=crossfx.service\n",
                prefix.display()
            ),
        );
        write(&prefix.join(MAN_DIR).join("crossfx.1.gz"), "man");
        write(
            &prefix.join(METAINFO),
            "<?xml?>\n<component type=\"desktop\">",
        );
        fs::create_dir_all(prefix.join("run")).expect("create");
    }

    fn check<'a>(report: &'a Report, name: &str) -> &'a Check {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no {name} check in {report:?}"))
    }

    fn statuses(report: &Report) -> Vec<(&'static str, Status)> {
        report.checks.iter().map(|c| (c.name, c.status)).collect()
    }

    /// A complete installation passes every check that runs. A scratch prefix
    /// ([`Environment::for_prefix`]) probes neither PipeWire and the bus, nor on Windows the
    /// host's audio, nor the browser server's four ports ([`BrowserProbe::Skip`]: the report must
    /// not depend on this host's ports, and a test never binds the real candidates): those report
    /// "not probed". On Windows the sound mode is then not read either, so the driver's checks —
    /// `audio_mode`, `fxsound_driver`, `original_fxsound` and `third_party_notices` — skip as
    /// `without_audio_the_drivers_checks_skip` has them. The browser server's check does run where
    /// it must — with its ports probed, here one port of this test only that nothing holds, the
    /// same installation passes it too (design §5.4: with no instance running, which candidates
    /// are free).
    #[test]
    fn a_complete_installation_passes_every_check_that_runs() {
        let (_tmp, mut env) = installed();
        let report = run(&env);
        assert!(report.ok(), "{}", report.to_text());
        assert_eq!(report.exit_code(), 0);
        for (name, status) in statuses(&report) {
            let expected = if matches!(
                name,
                "pipewire"
                    | "dbus"
                    | "windows_audio"
                    | "virtual_device"
                    | "audio_mode"
                    | "audio_input"
                    | "apo_registration"
                    | "fxsound_driver"
                    | "original_fxsound"
                    | "third_party_notices"
                    | "output_levels"
                    | "device_effects"
                    | "session_meters"
                    | "browser_server"
            ) {
                Status::Skip
            } else {
                Status::Ok
            };
            assert_eq!(status, expected, "{name}: {}", report.to_text());
        }
        assert_eq!(check(&report, "browser_server").detail, "not probed");

        let free = {
            let probe = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        env.browser = BrowserProbe::Ports(vec![free]);
        let report = run(&env);
        assert!(report.ok(), "{}", report.to_text());
        assert_eq!(report.exit_code(), 0);
        let browser = check(&report, "browser_server");
        assert_eq!(browser.status, Status::Ok, "{}", report.to_text());
        assert_eq!(browser.detail, format!("ports {free} free"));
        // Bound and let go at once: the port is free again.
        assert!(std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, free)).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_checks_come_in_a_fixed_order_with_stable_names() {
        let (_tmp, env) = installed();
        let names: Vec<&str> = run(&env).checks.iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "version",
                "install_prefix",
                "factory_presets",
                "voice_presets",
                "settings",
                "output_calibration",
                "output_chain",
                "input_chain",
                "apo_registration",
                "desktop_file",
                "app_icons",
                "status_icons",
                "systemd_unit",
                "dbus_service",
                "man_page",
                "metainfo",
                "runtime_dir",
                "pipewire",
                "dbus",
                "browser_server",
            ]
        );
    }

    /// Beside a running instance the browser check only connects: a port held stays held, a free
    /// one stays free and unbound, and the line points at the instance's own status (pa3). Ports
    /// of this test only, never the real candidates.
    #[test]
    fn beside_an_instance_the_browser_check_connects_and_binds_nothing() {
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held_port = held.local_addr().unwrap().port();
        let free_port = {
            let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let check = check_browser_server(&BrowserProbe::Connect(vec![held_port, free_port]));
        assert_eq!(check.status, Status::Ok, "{check:?}");
        assert!(check.detail.contains("crossfx --status"), "{check:?}");
        assert!(
            check
                .detail
                .contains(&format!("ports {held_port} in use, {free_port} not in use")),
            "{check:?}"
        );
        // The held port's listener saw a connection, and nothing kept the free one.
        held.set_nonblocking(true).unwrap();
        assert!(
            held.accept().is_ok(),
            "the check connected to the held port"
        );
        assert!(std::net::TcpListener::bind(("127.0.0.1", free_port)).is_ok());
        // With no instance, a held port is bound and found held.
        let alone = check_browser_server(&BrowserProbe::Ports(vec![held_port]));
        assert_eq!(alone.status, Status::Fail, "{alone:?}");
    }

    /// The listening state is read from the instance's `--status --json` (design §5.4, R2): an
    /// address, `null`, and anything else — a CrossFX before 1.1, or no document — says nothing.
    #[test]
    fn the_listening_state_is_read_from_the_instances_status() {
        assert_eq!(
            browser_listening_in_status(
                r#"{"power":true,"speed_mode":{"mode":"slowed","browser":{"listening":"127.0.0.1:21463","error":null}}}"#
            ),
            Some(Some("127.0.0.1:21463".to_owned()))
        );
        assert_eq!(
            browser_listening_in_status(
                r#"{"speed_mode":{"browser":{"listening":null,"error":"ports_busy"}}}"#
            ),
            Some(None)
        );
        for answer in [
            r#"{"version":"1.0.0","power":true}"#,
            r#"{"speed_mode":{"browser":{}}}"#,
            r#"{"speed_mode":{"browser":{"listening":27463}}}"#,
            "not json",
            "",
        ] {
            assert_eq!(browser_listening_in_status(answer), None, "{answer}");
        }
        assert_eq!(
            check_browser_server(&BrowserProbe::Instance(Some("127.0.0.1:21463".to_owned())))
                .detail,
            "listening on 127.0.0.1:21463"
        );
    }

    /// Beside an instance the self-test asks it for its status over the control channel and
    /// reports what it says (R2). The instance is this test's own, in a scratch directory.
    #[test]
    fn beside_an_instance_the_browser_check_asks_the_instance() {
        use crate::ipc::{Instance, Response};
        let dir = tempfile::tempdir().expect("scratch directory");
        let Instance::Primary(listener) = Instance::acquire_in(dir.path()).expect("acquire") else {
            panic!("expected to be primary");
        };
        let server = listener.serve().expect("serve");
        let mut env = Environment::for_prefix(dir.path());
        #[cfg(windows)]
        {
            env.control_pipe = Some(server.path().to_path_buf());
        }
        #[cfg(target_os = "linux")]
        {
            env.runtime_dir = server.path().parent().expect("a directory").to_path_buf();
        }
        let asking = std::thread::spawn(move || instance_browser(&env));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let forwarded = loop {
            if let Some(forwarded) = server.try_recv() {
                break forwarded;
            }
            assert!(std::time::Instant::now() < deadline, "never asked");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(
            forwarded.commands(),
            [crate::cli::Command::Status { json: true }]
        );
        forwarded.reply(Response::output(
            r#"{"speed_mode":{"browser":{"listening":"127.0.0.1:23463"}}}"#,
        ));
        assert_eq!(
            asking.join().expect("the asking thread"),
            Some(Some("127.0.0.1:23463".to_owned()))
        );
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_the_checks_come_in_a_fixed_order_with_stable_names() {
        let (_tmp, env) = installed();
        let names: Vec<&str> = run(&env).checks.iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "version",
                "install_prefix",
                "factory_presets",
                "voice_presets",
                "settings",
                "output_calibration",
                "output_chain",
                "input_chain",
                "windows_audio",
                "virtual_device",
                "audio_mode",
                "audio_input",
                "apo_registration",
                "fxsound_driver",
                "original_fxsound",
                "third_party_notices",
                "output_levels",
                "device_effects",
                "session_meters",
                "control_pipe",
                "browser_server",
            ]
        );
    }

    /// T-I3: a machine without audio — nothing probed, or no Windows audio service — gives skips
    /// only for the driver's checks.
    #[cfg(windows)]
    #[test]
    fn without_audio_the_drivers_checks_skip() {
        let (_tmp, env) = installed();
        let report = run(&env);
        for name in ["fxsound_driver", "original_fxsound", "third_party_notices"] {
            let check = report
                .checks
                .iter()
                .find(|check| check.name == name)
                .expect(name);
            assert_eq!(check.status, Status::Skip, "{name}: {}", check.detail);
        }
        for mode in [ModeCheck::NotRead, ModeCheck::Unreadable("no".to_owned())] {
            assert_eq!(check_fxsound_driver(true, &mode).status, Status::Skip);
            assert_eq!(
                check_third_party_notices(Path::new(r"C:\x\crossfx.exe"), &mode).status,
                Status::Skip
            );
        }
        assert_eq!(check_original_fxsound(None).status, Status::Skip);
        assert_eq!(check_original_fxsound(Some(false)).detail, "not running");
        assert_eq!(
            check_original_fxsound(Some(true)).detail,
            "running: CrossFX stands aside"
        );
    }

    #[cfg(windows)]
    fn read(facts: crossfx_core::audio_mode::ModeFacts) -> ModeCheck {
        ModeCheck::of(
            Some(Ok(crossfx_audio::ModeProbe {
                facts,
                devices: Vec::new(),
                playback: Vec::new(),
                microphone: Default::default(),
            })),
            &crossfx_core::AudioMode::Auto,
        )
    }

    #[cfg(windows)]
    #[test]
    fn a_silent_output_and_the_devices_effects_are_named_and_never_fail() {
        use crossfx_core::enhancers::{EffectFacts, Kind, OutputFacts, Spatial};
        use crossfx_core::silent_output::Levels;
        let output =
            |label: &str, is_virtual, levels: Option<(bool, u8)>| crossfx_audio::OutputLevels {
                id: label.to_owned(),
                label: label.to_owned(),
                is_virtual,
                is_default: false,
                levels: levels.map(|(muted, percent)| Levels { muted, percent }),
            };
        let check = check_output_levels(Some(Ok(vec![
            output("Speakers", false, Some((true, 0))),
            output("Headphones", false, Some((false, 0))),
            output("HDMI", false, None),
            output("USB", false, Some((false, 20))),
            output("CABLE Input", true, Some((true, 0))),
        ])));
        assert_eq!(check.status, Status::Ok);
        assert_eq!(
            check.detail,
            "Speakers is muted in Windows; Headphones is at 0 % in Windows"
        );
        assert_eq!(check_output_levels(Some(Ok(Vec::new()))).status, Status::Ok);
        let failed = || Some(Err("no answer".to_owned()));
        assert_eq!(check_output_levels(failed()).status, Status::Skip);
        assert_eq!(check_output_levels(None).status, Status::Skip);

        let check = check_device_effects(Some(Ok(EffectFacts {
            outputs: vec![
                OutputFacts {
                    label: "Speakers".to_owned(),
                    spatial: Some(Spatial::Off),
                    kinds: Some(vec![Kind::of(7)]),
                    products: vec!["Dolby".to_owned()],
                    ..OutputFacts::default()
                },
                OutputFacts::default(),
            ],
            microphones: Vec::new(),
        })));
        assert_eq!(check.status, Status::Ok);
        assert_eq!(
            check.detail,
            "Speakers: spatial sound off, loudness_equalizer, Dolby"
        );
        assert_eq!(
            check_device_effects(Some(Err("late".to_owned()))).status,
            Status::Skip
        );
        assert_eq!(check_device_effects(None).status, Status::Skip);
        assert_eq!(check_session_meters(Some(Ok(true))).status, Status::Ok);
        assert_eq!(check_session_meters(Some(Ok(false))).status, Status::Fail);
        assert_eq!(
            check_session_meters(Some(Err("gone".to_owned()))).status,
            Status::Skip
        );
        assert_eq!(check_session_meters(None).status, Status::Skip);
    }

    #[cfg(windows)]
    #[test]
    fn the_fxsound_driver_check_fails_only_for_a_driver_crossfx_installed_and_lost() {
        use crossfx_core::audio_mode::{CrossfxDriverFacts, DriverState, Edition, ModeFacts};
        let ours = |devnode, recorded| ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                devnode,
                edition: Edition::Setup,
                bundled: true,
                recorded,
                installed_version: crossfx_core::fxvad::DriverVersion::parse("14.1.0.0"),
                installed_date: crossfx_core::fxvad::DriverDate::parse_iso("2021-03-17"),
                ..CrossfxDriverFacts::default()
            },
            ..ModeFacts::default()
        };
        let working = check_fxsound_driver(true, &read(ours(Some(DriverState::Working), true)));
        assert_eq!(working.status, Status::Ok);
        assert_eq!(
            working.detail,
            "crossfx fxvad 14.1.0.0 (2021-03-17), working"
        );
        for devnode in [
            None,
            Some(DriverState::Problem(52)),
            Some(DriverState::DisabledDevice),
        ] {
            let lost = check_fxsound_driver(true, &read(ours(devnode, true)));
            assert_eq!(lost.status, Status::Fail, "{devnode:?}");
            assert!(
                lost.detail.contains("run CrossFX's setup again"),
                "{}",
                lost.detail
            );
        }
        // Not asked for: a skip that says why.
        let none = check_fxsound_driver(true, &read(ours(None, false)));
        assert_eq!(none.status, Status::Skip);
        assert_eq!(none.detail, "none (not_installed)");
        // Waiting for its restart.
        let mut pending = ours(None, true);
        pending.crossfx_driver.restart_pending = true;
        assert_eq!(
            check_fxsound_driver(true, &read(pending)).status,
            Status::Skip
        );
        // Another program's: ok while it works, a skip while it does not.
        let theirs = |state| ModeFacts {
            other_driver: Some(state),
            ..ModeFacts::default()
        };
        assert_eq!(
            check_fxsound_driver(true, &read(theirs(DriverState::Working))).status,
            Status::Ok
        );
        let broken = check_fxsound_driver(true, &read(theirs(DriverState::Problem(10))));
        assert_eq!(broken.status, Status::Skip);
        assert!(
            broken.detail.contains("another program's"),
            "{}",
            broken.detail
        );
    }

    /// T-S5: the notices an installed copy carries, in both installers' trees.
    #[cfg(windows)]
    #[test]
    fn the_third_party_notices_check_reads_both_installers_trees() {
        use crossfx_core::audio_mode::{CrossfxDriverFacts, Edition, ModeFacts};
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let exe = dir.join("crossfx.exe");
        let edition = |edition, bundled| {
            read(ModeFacts {
                crossfx_driver: CrossfxDriverFacts {
                    edition,
                    bundled,
                    ..CrossfxDriverFacts::default()
                },
                ..ModeFacts::default()
            })
        };
        // The .zip, and a source tree's build: skipped.
        assert_eq!(
            check_third_party_notices(&exe, &edition(Edition::Zip, true)).status,
            Status::Skip
        );
        // CrossFX's own notices missing: a failure that names them.
        let missing = check_third_party_notices(&exe, &edition(Edition::Setup, false));
        assert_eq!(missing.status, Status::Fail);
        assert!(
            missing.detail.contains("LICENSE, THIRD-PARTY-NOTICES.txt"),
            "{}",
            missing.detail
        );
        std::fs::write(dir.join("LICENSE"), "GNU GENERAL PUBLIC LICENSE").expect("write");
        std::fs::write(dir.join("THIRD-PARTY-NOTICES.txt"), "notices").expect("write");
        for edition_ in [Edition::Setup, Edition::Msi] {
            assert_eq!(
                check_third_party_notices(&exe, &edition(edition_, false)).status,
                Status::Ok,
                "{edition_:?} without the driver"
            );
            // With the driver: its three files are needed.
            let none = check_third_party_notices(&exe, &edition(edition_, true));
            assert_eq!(none.status, Status::Fail);
            assert!(
                none.detail.contains(r"drivers\fxvad\license.rtf"),
                "{}",
                none.detail
            );
        }
        let fxvad = dir.join("drivers").join("fxvad");
        std::fs::create_dir_all(&fxvad).expect("mkdir");
        std::fs::write(
            fxvad.join("LICENSE"),
            "                    GNU AFFERO GENERAL PUBLIC LICENSE\n",
        )
        .expect("write");
        std::fs::write(
            fxvad.join("license.rtf"),
            r"{\rtf1\ansi Microsoft Limited Public License\par}",
        )
        .expect("write");
        std::fs::write(
            fxvad.join("NOTICE.txt"),
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../packaging/windows/fxvad/NOTICE.txt"),
            )
            .expect("the repository's NOTICE.txt"),
        )
        .expect("write");
        for edition_ in [Edition::Setup, Edition::Msi] {
            let ok = check_third_party_notices(&exe, &edition(edition_, true));
            assert_eq!(ok.status, Status::Ok, "{}", ok.detail);
        }
        // An RTF that is no RTF, and a LICENSE that is not the AGPL: named.
        std::fs::write(
            fxvad.join("license.rtf"),
            "Microsoft Limited Public License",
        )
        .expect("write");
        std::fs::write(fxvad.join("LICENSE"), "MIT License").expect("write");
        let wrong = check_third_party_notices(&exe, &edition(Edition::Setup, true));
        assert_eq!(wrong.status, Status::Fail);
        assert!(
            wrong.detail.contains(r"drivers\fxvad\license.rtf (without"),
            "{}",
            wrong.detail
        );
        assert!(
            wrong.detail.contains(r"drivers\fxvad\LICENSE (without"),
            "{}",
            wrong.detail
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_audio_checks_say_what_is_missing_and_how_to_get_it() {
        use crate::win::audio::Service;
        assert_eq!(
            check_windows_audio(Some(&Service::Running)).status,
            Status::Ok
        );
        assert_eq!(
            check_windows_audio(Some(&Service::NotRunning("stopped"))).status,
            Status::Fail
        );
        assert_eq!(
            check_windows_audio(Some(&Service::Missing)).status,
            Status::Skip
        );
        assert_eq!(check_windows_audio(None).status, Status::Skip);

        // The sound mode's checks (mode-aware, the selector design §7.8; T-A11), resolved on
        // facts written out here as the engine's probe would read them.
        use crossfx_audio::ModeProbe;
        use crossfx_core::AudioMode;
        use crossfx_core::audio_mode::{
            CrossfxDriverFacts, DriverState, Edition, Entry, ModeFacts,
        };
        let speakers = || "Speakers (Realtek(R) Audio)".to_owned();
        let probe = |facts: ModeFacts, devices: Vec<(&str, Entry)>| {
            let mut playback = vec![speakers()];
            playback.extend(devices.iter().map(|(name, _)| (*name).to_owned()));
            Some(Ok(ModeProbe {
                facts,
                devices: devices
                    .into_iter()
                    .map(|(name, entry)| (name.to_owned(), entry))
                    .collect(),
                playback,
                microphone: Default::default(),
            }))
        };

        // No mode at all, where the driver cannot be offered (the .zip): VB-CABLE only.
        let nothing = ModeCheck::of(probe(ModeFacts::default(), vec![]), &AudioMode::Auto);
        let missing = check_virtual_device(true, &nothing);
        assert_eq!(missing.status, Status::Fail);
        assert!(
            missing
                .detail
                .starts_with("no virtual playback device among Speakers (Realtek(R) Audio): "),
            "the smoke test's soundless pattern: {}",
            missing.detail
        );
        assert!(missing.detail.contains("VB-CABLE"), "{}", missing.detail);
        assert!(
            missing.detail.contains("another virtual cable"),
            "{}",
            missing.detail
        );
        assert!(
            !missing.detail.contains("FxSound"),
            "the driver cannot be offered here: {}",
            missing.detail
        );
        let none = check_audio_mode(true, &nothing);
        assert_eq!(none.status, Status::Fail);
        assert!(none.detail.starts_with("none (auto): "), "{}", none.detail);

        // A machine with no playback device at all (a GitHub runner): the one virtual_device the
        // smoke test tolerates (smoke-test.ps1's $soundlessChecks, "among none: "; wave 5).
        let mut soundless = nothing.clone();
        if let ModeCheck::Read { playback, .. } = &mut soundless {
            playback.clear();
        }
        let runner = check_virtual_device(true, &soundless);
        assert_eq!(runner.status, Status::Fail);
        assert!(
            runner
                .detail
                .starts_with("no virtual playback device among none: "),
            "the smoke test's soundless pattern: {}",
            runner.detail
        );
        assert!(
            check_audio_mode(true, &soundless)
                .detail
                .ends_with(": no FxSound driver works and no virtual cable is installed")
        );

        // No mode at all in the setup edition, whose setup carries the driver: it is offered too.
        let offerable = ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                edition: Edition::Setup,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            ..ModeFacts::default()
        };
        let offered = check_virtual_device(
            true,
            &ModeCheck::of(probe(offerable, vec![]), &AudioMode::Auto),
        );
        assert_eq!(offered.status, Status::Fail);
        assert!(
            offered
                .detail
                .contains("add the FxSound driver with CrossFX's setup")
                && offered
                    .detail
                    .contains(crossfx_ui::state::CROSSFX_RELEASES_PAGE)
                && offered.detail.contains("VB-CABLE"),
            "{}",
            offered.detail
        );

        // A cable: whichever the engine classifies as one, a name that says nothing of VB-Audio
        // included.
        for name in [
            "CABLE Input (VB-Audio Virtual Cable)",
            "Line 1 (Virtual Audio Cable)",
        ] {
            let cable = ModeFacts {
                cable: true,
                ..ModeFacts::default()
            };
            let mode = ModeCheck::of(probe(cable, vec![(name, Entry::Cable)]), &AudioMode::Auto);
            let found = check_virtual_device(true, &mode);
            assert_eq!(found.status, Status::Ok, "{name}");
            assert_eq!(found.detail, format!("{name} (cable)"));
            let check = check_audio_mode(true, &mode);
            assert_eq!(
                (check.status, check.detail.as_str()),
                (Status::Ok, "cable (auto)")
            );
            // `apo` runs as auto without it, and says why (the APO's facts on this probe).
            let apo = check_audio_mode(
                true,
                &ModeCheck::of(probe(cable, vec![(name, Entry::Cable)]), &AudioMode::Apo),
            );
            assert_eq!(apo.status, Status::Ok);
            assert!(
                apo.detail.starts_with("cable (apo), unavailable: "),
                "{}",
                apo.detail
            );
            assert!(
                !apo.detail.contains("in_development"),
                "1.2.0 never says in development: {}",
                apo.detail
            );
        }

        // Both a driver of another program's and a cable: the effective entry's device is named.
        let both = ModeFacts {
            cable: true,
            other_driver: Some(DriverState::Working),
            ..ModeFacts::default()
        };
        let mode = ModeCheck::of(
            probe(
                both,
                vec![
                    ("CABLE Input (VB-Audio Virtual Cable)", Entry::Cable),
                    (
                        "FxSound Speakers (FxSound Audio Enhancer)",
                        Entry::FxsoundOther,
                    ),
                ],
            ),
            &AudioMode::Auto,
        );
        assert_eq!(
            check_virtual_device(true, &mode).detail,
            "FxSound Speakers (FxSound Audio Enhancer) (fxsound-other)"
        );
        assert_eq!(check_audio_mode(true, &mode).detail, "fxsound-other (auto)");

        assert_eq!(
            check_virtual_device(true, &ModeCheck::NotRead).status,
            Status::Skip
        );
        assert_eq!(
            check_audio_mode(true, &ModeCheck::NotRead).status,
            Status::Skip
        );
        assert_eq!(
            check_audio_mode(false, &ModeCheck::NotRead).detail,
            "not probed"
        );
        let unreadable = ModeCheck::of(Some(Err("no COM".to_owned())), &AudioMode::Auto);
        assert_eq!(check_virtual_device(true, &unreadable).status, Status::Fail);
        assert!(
            check_virtual_device(true, &unreadable)
                .detail
                .starts_with("the playback devices cannot be listed: ")
        );
        assert_eq!(check_audio_mode(true, &unreadable).status, Status::Skip);
        // The APO registration check (rev 4 R4-D42): ok "not set up" while not set up; a
        // failure only for an inconsistent registration that should be present.
        use crate::win::apo_state::ApoRegistration;
        let none = ApoRegistration::default();
        let check = check_apo_registration(true, true, Some(Ok(none)));
        assert_eq!(
            (check.status, check.detail.as_str()),
            (Status::Ok, "not set up")
        );
        let listed_but_broken = ApoRegistration {
            listed_endpoints: 1,
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(listed_but_broken)));
        assert_eq!(check.status, Status::Fail);
        assert!(
            check.detail.contains("listed on 1 endpoint"),
            "{}",
            check.detail
        );
        assert!(
            check.detail.contains("COM class is missing"),
            "{}",
            check.detail
        );
        let state_only = ApoRegistration {
            state_registered: true,
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(state_only)));
        assert_eq!(check.status, Status::Fail);
        assert!(
            check.detail.contains("EngineState says registered"),
            "{}",
            check.detail
        );
        let complete = ApoRegistration {
            com_class: true,
            audio_engine: true,
            dll_present: true,
            listed_endpoints: 2,
            listed_with_context: 2,
            state_registered: true,
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(complete.clone())));
        assert_eq!(check.status, Status::Ok);
        assert!(
            check.detail.contains("registered on 2 endpoint"),
            "{}",
            check.detail
        );
        assert_eq!(
            check_apo_registration(true, false, None).status,
            Status::Skip
        );
        assert_eq!(
            check_apo_registration(false, false, None).detail,
            "not probed"
        );
        // Capture checks: a listed microphone names the microphone; a broken capture listing or
        // capture COM without an endpoint fails.
        let with_capture = ApoRegistration {
            capture_com_class: true,
            capture_audio_engine: true,
            capture_dll_present: true,
            capture_listed_endpoints: 1,
            capture_listed_with_context: 1,
            capture_names: vec!["Microphone (USB Mic)".to_owned()],
            ..complete
        };
        let check = check_apo_registration(true, true, Some(Ok(with_capture.clone())));
        assert_eq!(check.status, Status::Ok);
        assert!(
            check.detail.contains("registered on 2 endpoint")
                && check.detail.contains("Microphone (USB Mic)"),
            "{}",
            check.detail
        );
        let broken_capture = ApoRegistration {
            capture_listed_endpoints: 1,
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(broken_capture)));
        assert_eq!(check.status, Status::Fail);
        assert!(
            check
                .detail
                .contains("capture effect listed on 1 microphone")
                && check.detail.contains("capture COM class is missing"),
            "{}",
            check.detail
        );
        let missing_context = ApoRegistration {
            capture_listed_endpoints: 1,
            capture_listed_with_context: 0,
            ..with_capture
        };
        let check = check_apo_registration(true, true, Some(Ok(missing_context)));
        assert_eq!(check.status, Status::Fail);
        assert!(
            check.detail.contains("microphone's context key is missing"),
            "{}",
            check.detail
        );
        let capture_com_only = ApoRegistration {
            capture_com_class: true,
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(capture_com_only)));
        assert_eq!(check.status, Status::Fail);
        assert!(
            check
                .detail
                .contains("no microphone lists CrossFX's microphone effect"),
            "{}",
            check.detail
        );
        let capture_only = ApoRegistration {
            capture_com_class: true,
            capture_audio_engine: true,
            capture_dll_present: true,
            capture_listed_endpoints: 1,
            capture_listed_with_context: 1,
            capture_names: vec!["USB Mic".to_owned()],
            ..ApoRegistration::default()
        };
        let check = check_apo_registration(true, true, Some(Ok(capture_only.clone())));
        assert_eq!(check.status, Status::Ok);
        assert!(
            check.detail.contains("registered on 1 endpoint") && check.detail.contains("USB Mic"),
            "{}",
            check.detail
        );
        // A sound microphone effect does not hide a broken render effect.
        let render_broken = ApoRegistration {
            audio_engine: true,
            dll_present: true,
            listed_endpoints: 2,
            listed_with_context: 2,
            ..capture_only.clone()
        };
        let check = check_apo_registration(true, true, Some(Ok(render_broken.clone())));
        assert_eq!(check.status, Status::Fail);
        assert_eq!(
            check.detail,
            "listed on 2 endpoint(s) but the COM class is missing"
        );
        let state_only = ApoRegistration {
            state_registered: true,
            ..capture_only
        };
        let check = check_apo_registration(true, true, Some(Ok(state_only)));
        assert_eq!(check.status, Status::Fail);
        // While its removal waits for a restart, a half-removed render effect is expected.
        let removing = ApoRegistration {
            pending_removal: true,
            ..render_broken
        };
        let check = check_apo_registration(true, true, Some(Ok(removing)));
        assert_eq!(check.status, Status::Ok);
    }

    #[cfg(windows)]
    #[test]
    fn the_sound_mode_the_self_test_resolves_is_the_settings_files_read_only() {
        use crossfx_core::AudioMode;
        let tmp = tempfile::tempdir().expect("temp dir");
        let path = tmp.path().join("settings.toml");
        assert_eq!(chosen_audio_mode(&path), AudioMode::Auto, "no file");
        std::fs::write(&path, "audio_mode = \"apo\"\n").expect("write");
        assert_eq!(chosen_audio_mode(&path), AudioMode::Apo);
        std::fs::write(&path, "power = \"yes\"\naudio_mode = \"cable\"\n").expect("write");
        assert_eq!(
            chosen_audio_mode(&path),
            AudioMode::Auto,
            "a file that does not parse"
        );
        assert!(
            path.exists() && !Settings::bad_path(&path).exists(),
            "nothing is moved aside"
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_audio_input_the_self_test_resolves_is_the_settings_files_read_only() {
        use crossfx_core::AudioInputMode;
        let tmp = tempfile::tempdir().expect("temp dir");
        let path = tmp.path().join("settings.toml");
        let (mode, enabled, pc) = chosen_audio_input(&path);
        assert_eq!(mode, AudioInputMode::Auto, "no file");
        assert_eq!((enabled, pc), (Settings::default().input_enabled, false));
        std::fs::write(
            &path,
            "audio_input_mode = \"apo\"\ninput_enabled = true\npc_sound_in_mic = true\n",
        )
        .expect("write");
        assert_eq!(chosen_audio_input(&path), (AudioInputMode::Apo, true, true));
        std::fs::write(&path, "power = \"yes\"\naudio_input_mode = \"cable\"\n").expect("write");
        let (mode, _, _) = chosen_audio_input(&path);
        assert_eq!(mode, AudioInputMode::Auto, "a file that does not parse");

        // The check summarizes the chosen input on the probe's facts, in the status line's form.
        use crossfx_core::audio_mode::{ApoFacts, ModeFacts};
        let facts = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
        let microphone = crossfx_audio::MicrophoneProbe {
            selected: crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false },
            windows_11: true,
            installed: true,
            ..Default::default()
        };
        let mode = ModeCheck::of(
            Some(Ok(crossfx_audio::ModeProbe {
                facts,
                devices: Vec::new(),
                playback: Vec::new(),
                microphone,
            })),
            &crossfx_core::AudioMode::Auto,
        );
        let check = check_audio_input(true, &mode, &AudioInputMode::Apo, true, false);
        assert_eq!(check.status, Status::Ok, "{check:?}");
        assert_eq!(check.detail, "none (apo), state: not_set_up");
        let win10 = ModeFacts {
            apo: ApoFacts {
                windows_11: false,
                ..facts.apo
            },
            ..ModeFacts::default()
        };
        let win10 = ModeCheck::of(
            Some(Ok(crossfx_audio::ModeProbe {
                facts: win10,
                devices: Vec::new(),
                playback: Vec::new(),
                microphone: Default::default(),
            })),
            &crossfx_core::AudioMode::Auto,
        );
        let check = check_audio_input(true, &win10, &AudioInputMode::Apo, true, false);
        assert_eq!(check.status, Status::Ok);
        assert!(
            check.detail.contains("unavailable: apo windows_10"),
            "{}",
            check.detail
        );
        assert_eq!(
            check_audio_input(
                true,
                &ModeCheck::NotRead,
                &AudioInputMode::Auto,
                true,
                false
            )
            .status,
            Status::Skip
        );
        assert_eq!(
            check_audio_input(
                true,
                &ModeCheck::Unreadable("no COM".to_owned()),
                &AudioInputMode::Auto,
                true,
                false,
            )
            .status,
            Status::Skip
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_audio_input_self_test_uses_capture_facts_and_frees_only_a_second_cable() {
        use crossfx_core::AudioInputMode;
        use crossfx_core::audio_mode::{ApoFacts, ModeFacts, SelectedMicrophone};
        let make_mode = |facts: ModeFacts,
                         chosen: &crossfx_core::AudioMode,
                         microphone: crossfx_audio::MicrophoneProbe| {
            ModeCheck::of(
                Some(Ok(crossfx_audio::ModeProbe {
                    facts,
                    devices: Vec::new(),
                    playback: Vec::new(),
                    microphone,
                })),
                chosen,
            )
        };
        let eligible = crossfx_audio::MicrophoneProbe {
            selected: SelectedMicrophone::Eligible { registered: true },
            capture_registered: true,
            windows_11: true,
            installed: true,
            ..Default::default()
        };
        let apo = ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            default_on: true,
            ..Default::default()
        };
        // One cable used by the output: auto input needs a second cable, not a free one.
        let one_cable = ModeFacts {
            apo,
            cable: true,
            microphone_cables: 1,
            ..Default::default()
        };
        let mode = make_mode(one_cable, &crossfx_core::AudioMode::Auto, eligible.clone());
        let check = check_audio_input(true, &mode, &AudioInputMode::Auto, true, false);
        assert_eq!(check.status, Status::Ok, "{check:?}");
        assert!(
            check.detail.contains("state: needs_second_cable"),
            "{}",
            check.detail
        );
        // Two cables: one stays free for the input even when the output runs on a cable.
        let two_cables = ModeFacts {
            apo,
            cable: true,
            microphone_cables: 2,
            ..Default::default()
        };
        let mode = make_mode(two_cables, &crossfx_core::AudioMode::Auto, eligible.clone());
        let check = check_audio_input(true, &mode, &AudioInputMode::Auto, true, false);
        assert!(check.detail.contains("cable (auto)"), "{}", check.detail);
        // No cable, non-APO output: auto does not choose the capture APO.
        let no_cable = ModeFacts {
            apo,
            ..Default::default()
        };
        let mode = make_mode(no_cable, &crossfx_core::AudioMode::Auto, eligible.clone());
        let check = check_audio_input(true, &mode, &AudioInputMode::Auto, true, false);
        assert!(check.detail.contains("state: no_cable"), "{}", check.detail);

        // A capture-only registration is reported as apo even when the render APO was removed.
        let render_removed = ModeFacts {
            apo: ApoFacts {
                registered: false,
                registration_present: true,
                removed_by_user: true,
                ..apo
            },
            ..Default::default()
        };
        let mode = make_mode(
            render_removed,
            &crossfx_core::AudioMode::Auto,
            eligible.clone(),
        );
        let check = check_audio_input(true, &mode, &AudioInputMode::Apo, true, false);
        assert_eq!(check.detail, "apo (apo)");

        // A render registration without the capture APO is not reported as apo.
        let render_registered = ModeFacts {
            apo: ApoFacts {
                registered: true,
                registration_present: true,
                ..apo
            },
            ..Default::default()
        };
        let unregistered_capture = crossfx_audio::MicrophoneProbe {
            selected: SelectedMicrophone::Eligible { registered: false },
            capture_registered: false,
            windows_11: true,
            installed: true,
            ..Default::default()
        };
        let mode = make_mode(
            render_registered,
            &crossfx_core::AudioMode::Auto,
            unregistered_capture,
        );
        let check = check_audio_input(true, &mode, &AudioInputMode::Apo, true, false);
        assert_eq!(check.detail, "none (apo), state: not_set_up");

        // Output APO chosen while its set-up is pending counts for auto input.
        let chosen_pending = ModeFacts {
            apo: ApoFacts {
                registered: false,
                registration_present: false,
                removed_by_user: false,
                ..apo
            },
            ..Default::default()
        };
        let mode = make_mode(chosen_pending, &crossfx_core::AudioMode::Apo, eligible);
        let check = check_audio_input(true, &mode, &AudioInputMode::Auto, true, false);
        assert!(check.detail.starts_with("apo (auto)"), "{}", check.detail);
    }

    #[cfg(windows)]
    #[test]
    fn the_control_pipe_is_free_until_an_instance_holds_it_and_is_never_connected_to() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let pipe = crate::win::pipe::path_in(tmp.path()).expect("a name");
        let free = check_control_pipe(Some(&pipe));
        assert_eq!(free.status, Status::Ok, "{}", free.detail);
        assert!(free.detail.ends_with("(free)"), "{}", free.detail);

        let crate::ipc::Instance::Primary(listener) =
            crate::ipc::Instance::acquire_in(tmp.path()).expect("acquire")
        else {
            panic!("the pipe was free");
        };
        let server = listener.serve().expect("serve");
        let running = check_control_pipe(Some(&pipe));
        assert_eq!(running.status, Status::Ok, "{}", running.detail);
        assert!(running.detail.contains("(in use:"), "{}", running.detail);
        assert!(server.try_recv().is_none(), "nothing reached the instance");
        assert_eq!(check_control_pipe(None).status, Status::Fail);
    }

    /// The name squatted by a sandboxed process of this user, which keeps CrossFX from starting:
    /// what the check sees of it is what it sees of a running CrossFX, a name in use, so it says
    /// that and how to tell the two apart — never that CrossFX is running.
    #[cfg(windows)]
    #[test]
    fn a_control_pipe_squatted_by_another_program_is_not_taken_for_a_running_crossfx() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let pipe = crate::win::pipe::path_in(tmp.path()).expect("a name");
        let _squatter = crate::win::pipe::squat(&pipe).expect("the squatter's pipe");
        assert!(
            matches!(
                crate::ipc::Instance::acquire_in(tmp.path()),
                Ok(crate::ipc::Instance::Secondary(_))
            ),
            "CrossFX would be the second of two, with nobody to talk to"
        );
        let held = check_control_pipe(Some(&pipe));
        assert_eq!(held.status, Status::Ok, "{}", held.detail);
        assert!(!held.detail.contains("is running"), "{}", held.detail);
        assert!(held.detail.contains("(in use:"), "{}", held.detail);
        assert!(
            held.detail.contains("`crossfx --status`"),
            "{}",
            held.detail
        );
        assert!(
            held.detail.contains("if it is refused or stays busy")
                && held
                    .detail
                    .contains("cannot start while another program holds it"),
            "{}",
            held.detail
        );
    }

    #[test]
    fn the_text_report_is_one_name_status_detail_line_per_check() {
        let (_tmp, env) = installed();
        let report = run(&env);
        let text = report.to_text();
        assert_eq!(text.lines().count(), report.checks.len());
        for (line, check) in text.lines().zip(&report.checks) {
            let (name, rest) = line.split_once(": ").expect("`name: status …`");
            assert_eq!(name, check.name);
            let status = rest.split(' ').next().expect("a status");
            assert!(matches!(status, "ok" | "skip" | "fail"), "{line}");
            assert_eq!(status, check.status.key());
        }
        assert!(text.starts_with(&format!("version: ok {}", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn the_json_report_is_one_document_with_version_checks_and_ok() {
        let (_tmp, env) = installed();
        let report = run(&env);
        let json = report.to_json();
        assert_eq!(
            json.lines().count(),
            1,
            "one line, so `| jq` and a line reader both work"
        );
        let value: Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(value["ok"], true);
        let checks = value["checks"].as_array().expect("an array");
        assert_eq!(checks.len(), report.checks.len());
        for (json, check) in checks.iter().zip(&report.checks) {
            assert_eq!(json["name"], check.name);
            assert_eq!(json["status"], check.status.key());
            assert_eq!(json["detail"], check.detail.as_str());
        }
        assert_eq!(report.render(true), json);
        assert_eq!(report.render(false), report.to_text());
    }

    #[test]
    fn one_failing_check_fails_the_report_and_a_skip_does_not() {
        let skipped = Report::new(vec![Check::ok("a", ""), Check::skip("b", "not here")]);
        assert!(skipped.ok());
        assert_eq!(skipped.exit_code(), 0);
        assert_eq!(skipped.to_text(), "a: ok\nb: skip not here");

        let failed = Report::new(vec![Check::ok("a", ""), Check::fail("b", "broken")]);
        assert!(!failed.ok());
        assert_eq!(failed.exit_code(), 1);
        let value: Value = serde_json::from_str(&failed.to_json()).expect("valid JSON");
        assert_eq!(value["ok"], false);
    }

    #[test]
    fn a_detail_is_kept_to_one_line() {
        let check = Check::fail("x", "first\n  second\tthird");
        assert_eq!(check.detail, "first second third");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_man_page_fails_that_check_alone() {
        let (tmp, env) = installed();
        fs::remove_file(tmp.path().join(MAN_DIR).join("crossfx.1.gz")).expect("remove");
        let report = run(&env);
        assert!(!report.ok());
        assert_eq!(report.exit_code(), 1);
        let failed: Vec<&str> = report
            .checks
            .iter()
            .filter(|c| c.status == Status::Fail)
            .map(|c| c.name)
            .collect();
        assert_eq!(failed, ["man_page"], "{}", report.to_text());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_uncompressed_man_page_counts_as_well() {
        let (tmp, _env) = installed();
        let dir = tmp.path().join(MAN_DIR);
        fs::rename(dir.join("crossfx.1.gz"), dir.join("crossfx.1")).expect("rename");
        assert_eq!(check_man_page(&dir).status, Status::Ok);
        // A page for something else is not ours.
        fs::rename(dir.join("crossfx.1"), dir.join("crossfxx.1")).expect("rename");
        assert_eq!(check_man_page(&dir).status, Status::Fail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn every_compressed_man_page_counts() {
        let (tmp, _env) = installed();
        let dir = tmp.path().join(MAN_DIR);
        let mut current = dir.join("crossfx.1.gz");
        for name in [
            "crossfx.1.zst",
            "crossfx.1.xz",
            "crossfx.1.bz2",
            "crossfx.1.gz",
        ] {
            let next = dir.join(name);
            fs::rename(&current, &next).expect("rename");
            let check = check_man_page(&dir);
            assert_eq!(check.status, Status::Ok, "{name}: {}", check.detail);
            assert_eq!(check.detail, next.display().to_string());
            current = next;
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_man_page_says_what_was_looked_for() {
        let (tmp, _env) = installed();
        let dir = tmp.path().join(MAN_DIR);
        fs::remove_file(dir.join("crossfx.1.gz")).expect("remove");
        let check = check_man_page(&dir);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.starts_with("missing: "), "{}", check.detail);
        assert!(
            check.detail.contains("crossfx.1.*") && check.detail.contains(&*dir.to_string_lossy()),
            "{}",
            check.detail
        );
        // No man1 directory at all, as in an image that installs no manual pages: the same.
        fs::remove_dir(&dir).expect("remove the directory");
        assert_eq!(check_man_page(&dir).status, Status::Fail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_status_icon_is_named() {
        let (tmp, env) = installed();
        fs::remove_file(tmp.path().join(&status_icons()[2])).expect("remove");
        let report = run(&env);
        let icons = check(&report, "status_icons");
        assert_eq!(icons.status, Status::Fail);
        assert!(
            icons.detail.contains("CrossFX-processing.svg"),
            "{}",
            icons.detail
        );
        assert_eq!(check(&report, "app_icons").status, Status::Ok);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_application_icon_missing_under_the_application_id_is_named() {
        let (tmp, env) = installed();
        let by_id = app_icons()
            .into_iter()
            .find(|icon| icon.contains("32x32/apps/io.github.blackixxce12.CrossFX.png"))
            .expect("the 32x32 icon under the application id is checked");
        fs::remove_file(tmp.path().join(&by_id)).expect("remove");
        let report = run(&env);
        let icons = check(&report, "app_icons");
        assert_eq!(icons.status, Status::Fail);
        assert!(
            icons.detail.contains("io.github.blackixxce12.CrossFX.png"),
            "{}",
            icons.detail
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_empty_icon_file_is_as_good_as_a_missing_one() {
        let (tmp, env) = installed();
        write(&tmp.path().join(&app_icons()[1]), "");
        assert_eq!(check(&run(&env), "app_icons").status, Status::Fail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_desktop_file_or_metainfo_that_is_not_one_fails() {
        let (tmp, env) = installed();
        write(&tmp.path().join(DESKTOP_FILE), "not a desktop entry");
        fs::remove_file(tmp.path().join(METAINFO)).expect("remove");
        let report = run(&env);
        assert_eq!(check(&report, "desktop_file").status, Status::Fail);
        let metainfo = check(&report, "metainfo");
        assert_eq!(metainfo.status, Status::Fail);
        assert!(
            metainfo.detail.starts_with("missing: "),
            "{}",
            metainfo.detail
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_unit_that_starts_another_binary_fails() {
        // The tarball's install.sh rewrites the unit for its prefix; one that still names
        // /usr/bin/crossfx under /usr/local starts nothing, or the wrong CrossFX.
        let (tmp, env) = installed();
        write(
            &tmp.path().join(SYSTEMD_UNIT),
            "[Service]\nExecStart=/usr/bin/crossfx --hide\n",
        );
        let unit = run(&env)
            .checks
            .into_iter()
            .find(|c| c.name == "systemd_unit")
            .unwrap();
        assert_eq!(unit.status, Status::Fail);
        assert!(
            unit.detail.contains("starts /usr/bin/crossfx"),
            "{}",
            unit.detail
        );

        write(&tmp.path().join(SYSTEMD_UNIT), "[Service]\nType=simple\n");
        assert_eq!(check(&run(&env), "systemd_unit").status, Status::Fail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_dbus_activation_file_fails_that_check_alone() {
        let (tmp, env) = installed();
        fs::remove_file(tmp.path().join(DBUS_SERVICE)).expect("remove");
        let report = run(&env);
        let service = check(&report, "dbus_service");
        assert_eq!(service.status, Status::Fail);
        assert!(
            service.detail.starts_with("missing: "),
            "{}",
            service.detail
        );
        let failed: Vec<&str> = report
            .checks
            .iter()
            .filter(|c| c.status == Status::Fail)
            .map(|c| c.name)
            .collect();
        assert_eq!(failed, ["dbus_service"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_dbus_activation_file_for_another_name_binary_or_unit_fails() {
        // The shipped file names /usr/bin/crossfx; the tarball's install.sh rewrites it for its
        // prefix as it rewrites the unit, and one it missed starts the wrong CrossFX, or none.
        let (tmp, env) = installed();
        let path = tmp.path().join(DBUS_SERVICE);
        let binary = format!("{}/bin/crossfx", tmp.path().display());
        for (file, says) in [
            (
                "[D-BUS Service]\nName=io.github.blackixxce12.CrossFX\n\
                 Exec=/usr/bin/crossfx --hide\nSystemdService=crossfx.service\n"
                    .to_owned(),
                "starts /usr/bin/crossfx",
            ),
            (
                format!(
                    "[D-BUS Service]\nName=org.kde.StatusNotifierWatcher\nExec={binary} --hide\n\
                     SystemdService=crossfx.service\n"
                ),
                "is for org.kde.StatusNotifierWatcher",
            ),
            (
                format!(
                    "[D-BUS Service]\nName=io.github.blackixxce12.CrossFX\nExec={binary} --hide\n"
                ),
                "hands the start to no unit",
            ),
            (
                format!(
                    "[D-BUS Service]\nName=io.github.blackixxce12.CrossFX\nExec={binary}\n\
                     SystemdService=pipewire.service\n"
                ),
                "hands the start to pipewire.service",
            ),
            (
                format!("[Desktop Entry]\nName=io.github.blackixxce12.CrossFX\nExec={binary}\n"),
                "has no [D-BUS Service]",
            ),
        ] {
            write(&path, &file);
            let service = check(&run(&env), "dbus_service").clone();
            assert_eq!(service.status, Status::Fail, "{file}");
            assert!(service.detail.contains(says), "{says}: {}", service.detail);
        }
    }

    /// The activation file and the unit as they ship, from `packaging/`.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_shipped_dbus_activation_file_passes_where_it_is_installed_as_it_ships() {
        // packaging/io.github.blackixxce12.CrossFX.service itself, under /usr as every package
        // puts it.
        let shipped = include_str!("../../../packaging/io.github.blackixxce12.CrossFX.service");
        let (tmp, env) = installed();
        let rewritten = shipped.replace(
            "/usr/bin/crossfx",
            &format!("{}/bin/crossfx", tmp.path().display()),
        );
        write(&tmp.path().join(DBUS_SERVICE), &rewritten);
        assert_eq!(check(&run(&env), "dbus_service").status, Status::Ok);
        let unit = include_str!("../../../packaging/crossfx.service");
        assert!(
            unit.lines()
                .any(|line| line == "BusName=io.github.blackixxce12.CrossFX"),
            "the unit the file activates names the bus name it is activated for"
        );
    }

    /// The shell script the shipped unit's `ExecStop=` runs, with CrossFX's path in it as it
    /// ships: the line is `-/bin/sh -c '<script>'`, the `-` letting a stop with no CrossFX to
    /// reach succeed.
    #[cfg(target_os = "linux")]
    fn shipped_stop_script() -> &'static str {
        let unit = include_str!("../../../packaging/crossfx.service");
        let stops: Vec<&str> = unit
            .lines()
            .filter_map(|line| line.strip_prefix("ExecStop="))
            .collect();
        let [stop] = stops.as_slice() else {
            panic!("the unit has one ExecStop, not {stops:?}");
        };
        stop.strip_prefix("-/bin/sh -c '")
            .and_then(|script| script.strip_suffix('\''))
            .unwrap_or_else(|| panic!("ExecStop is not a failure-tolerant /bin/sh -c: {stop}"))
    }

    /// Run the stop script as systemd would, with `$MAINPID` set to `main_pid` or unset, and with
    /// CrossFX replaced by an `echo` of its command line: what it prints is what it would run.
    #[cfg(target_os = "linux")]
    fn run_stop_script(main_pid: Option<&str>) -> String {
        let script = shipped_stop_script().replace("/usr/bin/crossfx", "echo /usr/bin/crossfx");
        let mut shell = std::process::Command::new("/bin/sh");
        shell.arg("-c").arg(script).env_remove("MAINPID");
        if let Some(pid) = main_pid {
            shell.env("MAINPID", pid);
        }
        let output = shell.output().expect("/bin/sh runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_units_stop_leaves_alone_an_instance_its_start_found_running() {
        // `crossfx --activated` exits 0 when CrossFX runs already; systemd still runs ExecStop
        // for that start, with $MAINPID unset, and --quit would then quit the other instance.
        assert_eq!(run_stop_script(None), "");
    }

    /// The stop names `/usr/bin/crossfx`, as `packaging/crossfx.service` ships it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_units_stop_quits_the_instance_it_started_while_that_runs() {
        assert_eq!(run_stop_script(Some("4242")), "/usr/bin/crossfx --quit\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_line_of_the_shipped_unit_quits_crossfx_outside_the_guarded_stop() {
        let unit = include_str!("../../../packaging/crossfx.service");
        let quitting: Vec<&str> = unit
            .lines()
            .filter(|line| !line.starts_with('#') && line.contains("--quit"))
            .collect();
        assert_eq!(
            quitting,
            [format!("ExecStop=-/bin/sh -c '{}'", shipped_stop_script())],
            "only the stop sends --quit, and only behind its $MAINPID test"
        );
        assert!(shipped_stop_script().starts_with("[ -z \"$MAINPID\" ] || "));
    }

    #[test]
    fn a_preset_that_does_not_parse_fails_the_presets_and_is_named() {
        let (tmp, env) = installed();
        let factsoft = installed_presets(tmp.path()).join("Factsoft");
        write(&factsoft.join("Broken.fac"), "this is not a preset\n");
        let report = run(&env);
        let presets = check(&report, "factory_presets");
        assert_eq!(presets.status, Status::Fail);
        assert!(presets.detail.contains("Broken.fac"), "{}", presets.detail);
        assert!(presets.detail.starts_with("1 of "), "{}", presets.detail);
    }

    #[test]
    fn the_factory_presets_are_counted_across_every_directory() {
        let (tmp, env) = installed();
        let presets = installed_presets(tmp.path());
        let expected = files_with_extension(&presets.join("Factsoft"), "fac")
            .unwrap()
            .len()
            + files_with_extension(&presets.join("BonusPresets"), "fac")
                .unwrap()
                .len();
        let found = check_factory_presets(&env.factory_preset_dirs);
        assert_eq!(found.status, Status::Ok);
        assert!(
            found
                .detail
                .starts_with(&format!("{expected} parsed from ")),
            "{}",
            found.detail
        );
    }

    #[test]
    fn no_presets_anywhere_is_a_failure_not_an_empty_success() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = vec![tmp.path().join("a"), tmp.path().join("b")];
        let fac = check_factory_presets(&dirs);
        assert_eq!(fac.status, Status::Fail);
        assert!(
            fac.detail.starts_with("no .fac presets in "),
            "{}",
            fac.detail
        );
        let voice = check_voice_presets(&dirs);
        assert_eq!(voice.status, Status::Fail);
        assert!(
            voice.detail.starts_with("no voice presets in "),
            "{}",
            voice.detail
        );
    }

    #[test]
    fn a_voice_preset_that_does_not_parse_fails_the_voice_presets() {
        let (tmp, env) = installed();
        write(
            &installed_presets(tmp.path()).join("Input/Broken.toml"),
            "name = [\n",
        );
        let voice = check(&run(&env), "voice_presets").clone();
        assert_eq!(voice.status, Status::Fail);
        assert!(voice.detail.contains("Broken.toml"), "{}", voice.detail);
    }

    #[test]
    fn the_voice_presets_come_from_the_first_directory_that_has_any() {
        // The rule `InputPreset::load_shipped` follows: the source tree's set shadows an installed
        // one, so a broken file in the shadowed directory is not what the application loads.
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        let count = copy_dir(&assets().join("Input"), &first, "toml");
        write(&second.join("Broken.toml"), "name = [\n");
        let voice = check_voice_presets(&[tmp.path().join("empty"), first.clone(), second]);
        assert_eq!(voice.status, Status::Ok, "{}", voice.detail);
        assert_eq!(
            voice.detail,
            format!("{count} parsed from {}", first.display())
        );
    }

    #[test]
    fn every_output_calibration_is_read_and_every_profile_raises_no_frequency() {
        use crossfx_core::calibration::OutputCalibration;
        assert_eq!(output_calibrations_check(&[]).status, Status::Ok);
        let mut good = OutputCalibration::new("dev", "");
        good.profile_on = true;
        good.preamp_db = -4.0;
        good.filters = vec!["LSC 105 4 0.7".to_owned(), "PK 3000 -3 2".to_owned()];
        good.speakers_on = true;
        good.invert = vec!["FR".to_owned()];
        good.timing_on = true;
        good.delays_ms.insert("FL".to_owned(), 20.0);
        good.delays_ms.insert("FR".to_owned(), 0.5);
        good.room_on = true;
        good.room_cuts = vec!["PK 300 -12 8".to_owned(), "PK 30 -0.5 0.5".to_owned()];
        assert_eq!(
            output_calibrations_check(std::slice::from_ref(&good)).status,
            Status::Ok
        );
        // A delay out of range and a room cut that would boost are both the self-test's failures.
        let mut late = good.clone();
        late.delays_ms.insert("FL".to_owned(), 20.5);
        let check = output_calibrations_check(&[late]);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("delay"), "{}", check.detail);
        let mut boosting = good.clone();
        boosting.room_cuts = vec!["PK 63 2 4".to_owned()];
        let check = output_calibrations_check(&[boosting]);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("room"), "{}", check.detail);
        let mut damaged = good.clone();
        damaged.filters.push("PK 3000 -3".to_owned());
        let check = output_calibrations_check(&[good.clone(), damaged]);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("dev"), "{}", check.detail);
        // The hearing check's part and the response, each alone; of the first no number is told.
        let mut sides = good.clone();
        sides.hearing_on = true;
        sides.hearing_left_db = vec![0.0, 0.0, 1.0, 2.0, 4.0, 6.0, 5.0];
        sides.response_on = true;
        sides.response_right = vec!["PK 1000 -4 1".to_owned()];
        assert_eq!(
            output_calibrations_check(std::slice::from_ref(&sides)).status,
            Status::Ok
        );
        let mut deaf = sides.clone();
        deaf.hearing_left_db[3] = 6.5;
        let check = output_calibrations_check(&[deaf]);
        assert_eq!(check.status, Status::Fail);
        assert_eq!(check.detail, "dev: the hearing part is off");
        // The tuning by ear: each part, and both together, and never a number of them.
        let mut tuned = good.clone();
        tuned.sweep_on = true;
        tuned.sweep_filters = vec!["PK 6200 3 5".to_owned()];
        tuned.tone_on = true;
        tuned.tone_filters = vec!["LSC 45 5 0.7".to_owned()];
        assert_eq!(
            output_calibrations_check(std::slice::from_ref(&tuned)).status,
            Status::Ok
        );
        for (sweep, tone, detail) in [
            ("PK 6200 -33 5", "LSC 45 5 0.7", "dev: the sweep is off"),
            ("PK 6200 3 5", "LSC 45", "dev: the tonal balance is off"),
        ] {
            tuned.sweep_filters = vec![sweep.to_owned()];
            tuned.tone_filters = vec![tone.to_owned()];
            let check = output_calibrations_check(std::slice::from_ref(&tuned));
            assert_eq!(
                (check.status, check.detail.as_str()),
                (Status::Fail, detail)
            );
        }
        tuned.sweep_filters = vec!["PK 60 9 1".to_owned()];
        tuned.tone_filters = vec!["PK 60 9 1".to_owned()];
        let check = output_calibrations_check(&[tuned]);
        assert_eq!(check.detail, "dev: the tuning by ear cannot be played");
        sides.response_right = vec!["PK 1000 3 1".to_owned(); 6];
        let check = output_calibrations_check(&[sides]);
        assert_eq!(check.status, Status::Fail, "18 dB in one place");
        assert!(check.detail.contains("full-range"), "{}", check.detail);
        let mut boost = good;
        boost.filters = vec!["PK 1000 20 1".to_owned()];
        let check = output_calibrations_check(&[boost]);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("preamp"), "{}", check.detail);

        let tmp = tempfile::tempdir().expect("tmp");
        assert_eq!(
            check_output_calibrations(&tmp.path().join("settings.toml")).status,
            Status::Ok
        );
        let broken = tmp.path().join("broken.toml");
        std::fs::write(&broken, "power = [").expect("write");
        assert_eq!(check_output_calibrations(&broken).status, Status::Skip);
    }

    #[test]
    fn no_settings_file_yet_is_fine() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = check_settings(&tmp.path().join("settings.toml"));
        assert_eq!(settings.status, Status::Ok);
        assert!(
            settings.detail.contains("defaults apply"),
            "{}",
            settings.detail
        );
    }

    #[test]
    fn a_settings_file_that_parses_is_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        Settings::default().save_to(&path).expect("save");
        assert_eq!(check_settings(&path).status, Status::Ok);
    }

    #[test]
    fn a_broken_settings_file_fails_with_its_line_and_is_left_where_it_is() {
        // `Settings::load` would move it aside; the self-test writes nothing, so the file a user
        // is asked about is still there to be looked at.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        write(&path, "theme_mode = \"dark\"\npower = \"yes\"\n");
        let settings = check_settings(&path);
        assert_eq!(settings.status, Status::Fail);
        assert!(settings.detail.contains("line 2"), "{}", settings.detail);
        assert!(
            settings.detail.contains("settings.toml.bad"),
            "{}",
            settings.detail
        );
        assert!(path.is_file(), "the file was moved");
        assert!(
            !Settings::bad_path(&path).exists(),
            "the file was moved aside"
        );
    }

    #[test]
    fn a_settings_file_that_is_not_utf8_fails_and_names_where_it_will_be_moved() {
        // `Settings::load` moves it aside now, beside any `.bad` already there; the self-test
        // says where, and moves nothing.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        fs::write(&path, b"# \xc7\xe2\xf3\xea\npower = false\n").unwrap();
        fs::write(Settings::bad_path(&path), "an earlier one").unwrap();
        let settings = check_settings(&path);
        assert_eq!(settings.status, Status::Fail);
        assert!(
            settings.detail.contains("settings.toml.2.bad"),
            "{}",
            settings.detail
        );
        assert!(path.is_file(), "the file was moved");
        assert!(!tmp.path().join("settings.toml.2.bad").exists());
    }

    #[test]
    fn a_directory_in_place_of_the_settings_file_fails_and_is_not_promised_a_move() {
        // `Settings::load_from` leaves a directory where it is on every OS; the self-test
        // must not say it will be moved aside as `settings.toml.bad`.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        fs::create_dir(&path).unwrap();
        let settings = check_settings(&path);
        assert_eq!(settings.status, Status::Fail);
        assert!(!settings.detail.contains(".bad"), "{}", settings.detail);
        assert!(
            !settings.detail.contains("move it aside"),
            "{}",
            settings.detail
        );
        assert!(path.is_dir(), "the directory was moved");
    }

    #[cfg(windows)]
    #[test]
    fn a_held_settings_file_fails_and_is_not_promised_a_move() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        fs::write(&path, "power = false\n").unwrap();
        let _holder = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let settings = check_settings(&path);
        assert_eq!(settings.status, Status::Fail);
        assert!(!settings.detail.contains(".bad"), "{}", settings.detail);
    }

    #[test]
    fn the_self_test_writes_nothing_under_the_prefix() {
        let (tmp, env) = installed();
        write(&env.settings_path, "power = \"yes\"\n");
        let listing = |root: &Path| {
            let mut all = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for entry in fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
                    let path = entry.path();
                    let meta = fs::metadata(&path).unwrap();
                    if meta.is_dir() {
                        stack.push(path.clone());
                    }
                    all.push((path, meta.len(), meta.modified().ok()));
                }
            }
            all.sort();
            all
        };
        let before = listing(tmp.path());
        let report = run(&env);
        assert!(!report.ok(), "the broken settings file fails");
        assert_eq!(
            listing(tmp.path()),
            before,
            "the self-test changed the prefix"
        );
        #[cfg(target_os = "linux")]
        assert!(
            !env.runtime_dir.exists(),
            "the runtime directory was created"
        );
    }

    #[test]
    fn the_output_chain_runs_offline_and_comes_out_finite_and_audible() {
        let chain = check_output_chain();
        assert_eq!(chain.status, Status::Ok, "{}", chain.detail);
        assert!(chain.detail.contains("dBFS"), "{}", chain.detail);
    }

    #[test]
    fn the_input_chain_runs_offline_with_rnnoise_running() {
        let chain = check_input_chain();
        assert_eq!(chain.status, Status::Ok, "{}", chain.detail);
        assert!(chain.detail.contains("RNNoise running"), "{}", chain.detail);
        // RNNoise's 960 frames (design §2 & 3), whatever else the chain adds.
        let latency: usize = chain
            .detail
            .split("latency ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .and_then(|n| n.parse().ok())
            .expect("the detail names the latency");
        assert!(latency >= 960, "{}", chain.detail);
    }

    #[test]
    fn the_offline_runner_reports_the_first_sample_that_is_not_finite() {
        let mut calls = 0;
        let result = run_offline(|buffer| {
            calls += 1;
            if calls == 3 {
                buffer[10] = f32::NAN;
            }
        });
        assert_eq!(result, Err(2 * TEST_BLOCK + 5));
        let peak = run_offline(|buffer| buffer.fill(0.0)).expect("finite");
        assert_eq!(peak, 0.0);
        assert_eq!(peak_dbfs(peak), "silence");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_binary_under_bin_is_installed_under_the_directory_above() {
        assert_eq!(
            Layout::of_exe(Path::new("/usr/bin/crossfx")),
            Layout::Installed {
                prefix: PathBuf::from("/usr")
            }
        );
        assert_eq!(
            Layout::of_exe(Path::new("/usr/local/bin/crossfx")),
            Layout::Installed {
                prefix: PathBuf::from("/usr/local")
            }
        );
    }

    #[test]
    fn a_binary_in_a_cargo_target_directory_is_the_source_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("Cargo.toml"), "[workspace]\n");
        fs::create_dir_all(root.join("assets/presets")).unwrap();
        let exe = root.join("target/release/crossfx");
        assert_eq!(
            Layout::of_exe(&exe),
            Layout::SourceTree {
                root: root.to_path_buf()
            }
        );
        // Without the checkout around it, the same shape is just an odd prefix.
        let bare = tempfile::tempdir().unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(
            Layout::of_exe(&bare.path().join("target/release/crossfx")),
            Layout::Installed {
                prefix: bare.path().join("target")
            }
        );
        // On Windows, the folder the binary is in.
        #[cfg(windows)]
        assert_eq!(
            Layout::of_exe(&bare.path().join("target/release/crossfx.exe")),
            Layout::Installed {
                prefix: bare.path().join("target/release")
            }
        );
    }

    #[test]
    fn this_checkout_is_recognised_as_the_source_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(matches!(
            Layout::of_exe(&root.join("target/debug/crossfx")),
            Layout::SourceTree { .. }
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn from_the_source_tree_the_install_only_files_are_skipped() {
        let (_tmp, mut env) = installed();
        env.layout = Layout::SourceTree {
            root: PathBuf::from("/src/crossfx"),
        };
        let report = run(&env);
        for name in [
            "desktop_file",
            "app_icons",
            "status_icons",
            "systemd_unit",
            "dbus_service",
            "man_page",
            "metainfo",
        ] {
            assert_eq!(check(&report, name).status, Status::Skip, "{name}");
        }
        assert!(report.ok(), "{}", report.to_text());
        assert!(
            check(&report, "install_prefix")
                .detail
                .starts_with("source tree ")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_runtime_directory_is_fine_existing_or_creatable_and_not_otherwise() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("crossfx");
        let creatable = check_runtime_dir(&dir);
        assert_eq!(creatable.status, Status::Ok);
        assert!(creatable.detail.contains("created at start"));
        assert!(!dir.exists(), "checking created it");

        fs::create_dir(&dir).unwrap();
        assert_eq!(check_runtime_dir(&dir).status, Status::Ok);

        let file = tmp.path().join("file");
        write(&file, "x");
        assert_eq!(check_runtime_dir(&file).status, Status::Fail);
        assert_eq!(
            check_runtime_dir(&file.join("crossfx")).status,
            Status::Fail
        );
        assert_eq!(
            check_runtime_dir(&tmp.path().join("no/such/crossfx")).status,
            Status::Fail
        );

        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert_eq!(check_runtime_dir(&link).status, Status::Fail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_runtime_directory_too_deep_for_the_socket_fails_exactly_where_binding_it_would() {
        // Seen for real: with `XDG_RUNTIME_DIR` deep in a scratch directory the self-test said
        // `runtime_dir: ok`, and the application then could not claim its control socket.
        let tmp = tempfile::tempdir().unwrap();
        // A directory whose control socket's path is exactly `len` bytes long.
        let dir_for = |len: usize| {
            let fixed = tmp.path().as_os_str().len() + 1 + 1 + crate::ipc::SOCKET_NAME.len();
            tmp.path().join("d".repeat(len - fixed))
        };
        for len in [SUN_PATH_LEN - 1, SUN_PATH_LEN, SUN_PATH_LEN + 40] {
            let dir = dir_for(len);
            fs::create_dir(&dir).unwrap();
            let socket = dir.join(crate::ipc::SOCKET_NAME);
            assert_eq!(socket.as_os_str().len(), len);

            let check = check_runtime_dir(&dir);
            let binds = std::os::unix::net::UnixListener::bind(&socket).is_ok();
            assert_eq!(
                binds,
                len < SUN_PATH_LEN,
                "the limit is not where it was taken to be"
            );
            assert_eq!(
                check.status == Status::Ok,
                binds,
                "{len} bytes: {}",
                check.detail
            );
            if !binds {
                assert!(
                    check.detail.contains(&len.to_string()),
                    "the report should say how long the path is: {}",
                    check.detail
                );
            }
        }

        // A directory that would be created at start, under a parent that is there and writable,
        // is no better for not existing yet.
        let absent = dir_for(SUN_PATH_LEN + 40).join("crossfx");
        let check = check_runtime_dir(&absent);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("socket"), "{}", check.detail);
    }

    #[test]
    fn a_status_file_gives_the_filesystem_gid_and_the_supplementary_groups() {
        let status = "Name:\tcrossfx\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\t1001\t1002\t1003\n\
                      Groups:\t4 24 27 1000 \nVmPeak:\t 1 kB\n";
        assert_eq!(groups_from_status(status), vec![1003, 4, 24, 27, 1000]);
        assert!(groups_from_status("Name:\tx\nGroups:\t\n").is_empty());
        assert!(groups_from_status("").is_empty());
    }

    #[test]
    fn only_the_class_of_bits_that_is_the_callers_decides_whether_they_may_create() {
        let user = |uid: u32, groups: &[u32]| Caller {
            uid,
            groups: groups.to_vec(),
        };
        // The owner is weighed by the owner's bits alone: a directory 0o077 shuts its owner out.
        assert!(may_create_in(1000, 100, 0o040_700, &user(1000, &[100])));
        assert!(!may_create_in(1000, 100, 0o040_077, &user(1000, &[100])));
        assert!(!may_create_in(1000, 100, 0o040_500, &user(1000, &[])));
        // A member of the group, by the group's bits alone, not by the others'.
        assert!(may_create_in(0, 100, 0o040_730, &user(1001, &[100])));
        assert!(!may_create_in(0, 100, 0o040_703, &user(1001, &[100])));
        // Anyone else by the others' bits; write without search, or search without write, is not enough.
        assert!(may_create_in(0, 100, 0o041_777, &user(1001, &[7])));
        assert!(!may_create_in(0, 100, 0o040_755, &user(1001, &[7])));
        assert!(!may_create_in(0, 100, 0o040_752, &user(1001, &[7])));
        assert!(!may_create_in(0, 100, 0o040_751, &user(1001, &[7])));
        // Root may, whatever the mode.
        assert!(may_create_in(1000, 100, 0o040_000, &user(0, &[])));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_runtime_directory_another_account_owns_fails_where_the_start_cannot_set_its_mode() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        // `prepare_dir` sets the directory to 0700 at every start, and EPERM stops the start for
        // anyone but its owner or root: the shared `/tmp/crossfx-<uid>` of an earlier account, or
        // of one that was deleted, is the way to it. Said as `ok` before, whatever the mode.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("crossfx");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        let owner = fs::metadata(&dir).unwrap().uid();
        let user = |uid: u32| Caller {
            uid,
            groups: Vec::new(),
        };

        let stranger = check_runtime_dir_as(&dir, &user(owner + 1));
        assert_eq!(stranger.status, Status::Fail, "{}", stranger.detail);
        assert!(
            stranger.detail.contains(&format!("uid {owner}"))
                && stranger.detail.contains(&format!("uid {}", owner + 1)),
            "the report should name both accounts: {}",
            stranger.detail
        );
        assert_eq!(check_runtime_dir_as(&dir, &user(owner)).status, Status::Ok);
        assert_eq!(check_runtime_dir_as(&dir, &user(0)).status, Status::Ok);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_runtime_directory_to_be_made_needs_a_parent_its_caller_may_write_to() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        // Creating it takes write and search on the parent for the caller's own class of bits,
        // which `permissions().readonly()` (no write bit for anyone) did not say.
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("run");
        fs::create_dir(&parent).unwrap();
        let dir = parent.join("crossfx");
        let meta = fs::metadata(&parent).unwrap();
        let (owner, group) = (meta.uid(), meta.gid());
        let check = |mode: u32, uid: u32, groups: Vec<u32>| {
            fs::set_permissions(&parent, fs::Permissions::from_mode(mode)).unwrap();
            let outcome = check_runtime_dir_as(&dir, &Caller { uid, groups });
            assert!(!dir.exists(), "checking created it");
            outcome
        };

        assert_eq!(check(0o700, owner, vec![]).status, Status::Ok);
        // Not as root: the owner of a directory made by root is root, which may write to anything.
        // The owner without a write bit is also in the table test above.
        if owner != 0 {
            assert_eq!(check(0o500, owner, vec![]).status, Status::Fail);
        }
        // Another account gets nothing from the owner's bits, nor from a write bit that is not
        // theirs: this parent is "not read-only", and still not theirs to write to.
        let stranger = owner + 1;
        assert_eq!(check(0o755, stranger, vec![]).status, Status::Fail);
        assert_eq!(check(0o702, stranger, vec![]).status, Status::Fail);
        let refused = check(0o770, stranger, vec![]);
        assert_eq!(refused.status, Status::Fail, "{}", refused.detail);
        assert!(
            refused.detail.contains(&format!("uid {stranger}")),
            "{}",
            refused.detail
        );
        assert_eq!(check(0o703, stranger, vec![]).status, Status::Ok);
        // A member of the parent's group, by the group's bits.
        assert_eq!(check(0o730, stranger, vec![group]).status, Status::Ok);
        assert_eq!(check(0o703, stranger, vec![group]).status, Status::Fail);
        // Root, whatever the mode.
        assert_eq!(check(0o500, 0, vec![]).status, Status::Ok);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_is_skipped_without_a_runtime_directory_or_a_socket() {
        assert_eq!(check_pipewire(None).status, Status::Skip);
        let tmp = tempfile::tempdir().unwrap();
        let skipped = check_pipewire(Some(tmp.path()));
        assert_eq!(skipped.status, Status::Skip);
        assert!(skipped.detail.contains("pipewire-0"), "{}", skipped.detail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_is_ok_when_something_answers_on_its_socket() {
        let tmp = tempfile::tempdir().unwrap();
        let _server = std::os::unix::net::UnixListener::bind(tmp.path().join("pipewire-0"))
            .expect("bind a stand-in server");
        let check = check_pipewire(Some(tmp.path()));
        assert_eq!(check.status, Status::Ok, "{}", check.detail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pipewire_socket_nobody_answers_on_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pipewire-0");
        // A socket file left behind by a server that is gone.
        drop(std::os::unix::net::UnixListener::bind(&path).expect("bind"));
        assert_eq!(check_pipewire(Some(tmp.path())).status, Status::Fail);

        // And something that is not a socket at all.
        fs::remove_file(&path).unwrap();
        write(&path, "");
        let check = check_pipewire(Some(tmp.path()));
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("not a socket"), "{}", check.detail);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dbus_is_skipped_unset_probed_by_path_and_believed_otherwise() {
        assert_eq!(check_dbus(None).status, Status::Skip);

        let tmp = tempfile::tempdir().unwrap();
        let bus = tmp.path().join("bus");
        let address = format!("unix:path={},guid=0123", bus.display());
        assert_eq!(
            check_dbus(Some(&address)).status,
            Status::Fail,
            "no socket yet"
        );
        let _server = std::os::unix::net::UnixListener::bind(&bus).expect("bind");
        let ok = check_dbus(Some(&address));
        assert_eq!(ok.status, Status::Ok, "{}", ok.detail);

        // The second of two addresses is found too.
        let two = format!("unix:abstract=/tmp/dbus-x;unix:path={}", bus.display());
        assert_eq!(check_dbus(Some(&two)).status, Status::Ok);

        let abstract_only = check_dbus(Some("unix:abstract=/tmp/dbus-x"));
        assert_eq!(abstract_only.status, Status::Ok);
        assert!(abstract_only.detail.contains("not probed"));
    }

    #[test]
    fn the_detected_environment_uses_the_application_s_own_directories() {
        let env = Environment::detect();
        assert_eq!(
            env.factory_preset_dirs,
            PresetStore::with_default_dirs().factory_dirs()
        );
        assert_eq!(env.voice_preset_dirs, InputPreset::default_dirs());
        assert_eq!(env.settings_path, Settings::config_path());
        #[cfg(target_os = "linux")]
        assert_eq!(env.runtime_dir, crate::ipc::runtime_dir());
        #[cfg(windows)]
        assert_eq!(env.control_pipe, crate::win::pipe::default_path().ok());
        assert_eq!(env.layout, Layout::of_exe(&env.exe));
    }
}
