//! What the Windows engine sees, without changing anything: every endpoint as it is classified,
//! the virtual device each lane would stand on, the formats the streams would run at, the defaults
//! and the original FxSound.
//!
//! Read only: endpoints are enumerated and their property stores read, a throw-away audio client
//! per endpoint is asked for its mix format and released uninitialised, the virtual device's volume
//! is read, the default-device policy is created and asked one endpoint's mix format — the check
//! that its class and layout are the ones `super::com` declares — CrossFX's record of the defaults
//! it holds is read (`super::record`), and the process list is read. No stream is opened, no
//! default written, nothing registered.

use std::fmt::Write as _;
use std::time::Instant;

use crossfx_core::DeviceDirection;
use crossfx_core::enhancers::EffectFacts;
use crossfx_core::silent_output::Levels;

use super::com;
use super::deadline::{self, Waited};
use super::defaults::{Defaults, Role};
use super::endpoints::{self, Endpoint};
use super::enhancers;
use super::format::{MixFormat, StreamFormat};
use super::likely;
use super::original;
use crate::AudioError;
use crate::devices::{self, Preference, SelectionMemory};

/// A report of what the Windows engine sees (module docs), as text for a person to read.
///
/// Runs on a thread of its own, in the multithreaded apartment, so that it may be called from any
/// thread — a GUI's single-threaded one included.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
pub fn probe() -> Result<String, AudioError> {
    std::thread::Builder::new()
        .name("crossfx-probe".to_owned())
        .spawn(report)
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
        .join()
        .unwrap_or_else(|_| {
            Err(AudioError::WindowsAudioUnavailable(
                "the probe's thread panicked".to_owned(),
            ))
        })
}

/// Every endpoint Windows remembers, unplugged and disabled ones too, with its state, the roles it
/// is the default for and its ID: a section of "Save diagnostics…". Read only, on a thread of its
/// own as [`probe`] is.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
pub fn endpoint_list() -> Result<String, AudioError> {
    let unavailable =
        |error: windows_core::Error| AudioError::WindowsAudioUnavailable(error.message());
    std::thread::Builder::new()
        .name("crossfx-endpoints".to_owned())
        .spawn(move || {
            let _apartment = com::Apartment::join().map_err(unavailable)?;
            let enumerator = com::Enumerator::new().map_err(unavailable)?;
            let mut out = String::new();
            for direction in DeviceDirection::ALL {
                let known = enumerator.every_endpoint(direction).map_err(unavailable)?;
                list_endpoints(&mut out, direction, &known, &enumerator.defaults(direction));
            }
            Ok(out)
        })
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
        .join()
        .unwrap_or_else(|_| {
            Err(AudioError::WindowsAudioUnavailable(
                "the endpoints' thread panicked".to_owned(),
            ))
        })
}

/// The effects Windows and the devices' makers apply, read once for the self-test, on a thread of
/// its own and for no longer than the engine would wait (`enhancers`). Read only, with no stream
/// and no administrator rights.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when the endpoints cannot be listed, or Windows does
/// not answer in time.
pub fn device_effects() -> Result<EffectFacts, AudioError> {
    let unavailable = |what: &str| AudioError::WindowsAudioUnavailable(what.to_owned());
    let read = deadline::spawn("crossfx-effects", enhancers::READ_TIMEOUT, |sender| {
        let Ok(_apartment) = com::Apartment::join() else {
            return;
        };
        let endpoints: Vec<Endpoint> = com::Enumerator::new()
            .map(|enumerator| {
                DeviceDirection::ALL
                    .into_iter()
                    .filter_map(|direction| enumerator.endpoints(direction).ok())
                    .flatten()
                    .collect()
            })
            .unwrap_or_default();
        if let Some(facts) = enhancers::read_windows(&enhancers::Wanted::all(&endpoints)) {
            let _ = sender.send(facts);
        }
    })
    .map_err(|error| unavailable(&error.to_string()))?;
    match read.wait(Instant::now() + enhancers::READ_TIMEOUT) {
        Waited::Done(facts) => Ok(facts),
        Waited::Lost => Err(unavailable("the devices' effects could not be read")),
        Waited::Pending | Waited::Overdue => Err(unavailable(
            "Windows did not answer for the devices' effects",
        )),
    }
}

/// An active output's mute and slider ([`output_levels`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLevels {
    /// The endpoint's ID, which is the device's name among the devices.
    pub id: String,
    /// The name it is shown by.
    pub label: String,
    /// FxSound's device or a cable: nothing the user listens to.
    pub is_virtual: bool,
    /// The default for music and films.
    pub is_default: bool,
    /// Its mute and slider; `None` when they cannot be read.
    pub levels: Option<Levels>,
}

/// Every active output's mute and slider, for the self-test: read only, on a thread of its own as
/// [`probe`] is.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
pub fn output_levels() -> Result<Vec<OutputLevels>, AudioError> {
    let unavailable =
        |error: windows_core::Error| AudioError::WindowsAudioUnavailable(error.message());
    std::thread::Builder::new()
        .name("crossfx-levels".to_owned())
        .spawn(move || {
            let _apartment = com::Apartment::join().map_err(unavailable)?;
            let enumerator = com::Enumerator::new().map_err(unavailable)?;
            let default = enumerator
                .defaults(DeviceDirection::Output)
                .get(Role::Multimedia)
                .map(str::to_owned);
            let outputs = enumerator
                .endpoints(DeviceDirection::Output)
                .map_err(unavailable)?;
            Ok(outputs
                .into_iter()
                .map(|endpoint| OutputLevels {
                    label: endpoint.label().to_owned(),
                    is_virtual: endpoint.virtual_kind().is_some(),
                    is_default: default.as_deref() == Some(endpoint.id.as_str()),
                    levels: enumerator
                        .device(&endpoint.id)
                        .and_then(|device| device.volume_levels())
                        .ok()
                        .and_then(|(scalar, _, muted, _)| Levels::new(muted, scalar)),
                    id: endpoint.id,
                })
                .collect())
        })
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
        .join()
        .unwrap_or_else(|_| {
            Err(AudioError::WindowsAudioUnavailable(
                "the levels' thread panicked".to_owned(),
            ))
        })
}

/// Whether the playback sessions of the default output endpoint can be listed — and so their
/// meters read — for `--self-test` (item 3.6, design S §6.2). Read only: the sessions are listed
/// and let go, on a thread of its own in the multithreaded apartment, and nothing is changed.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when COM, the MMDevice API or the endpoint's session
/// manager cannot be reached.
pub fn session_meters() -> Result<bool, AudioError> {
    let unavailable =
        |error: windows_core::Error| AudioError::WindowsAudioUnavailable(error.message());
    std::thread::Builder::new()
        .name("crossfx-session-meters".to_owned())
        .spawn(move || {
            let _apartment = com::Apartment::join().map_err(unavailable)?;
            let enumerator = com::Enumerator::new().map_err(unavailable)?;
            let defaults = enumerator.defaults(DeviceDirection::Output);
            let id = defaults
                .get(Role::Multimedia)
                .or_else(|| defaults.get(Role::Console))
                .ok_or_else(|| {
                    AudioError::WindowsAudioUnavailable("no default playback endpoint".to_owned())
                })?
                .to_owned();
            let device = enumerator.device(&id).map_err(unavailable)?;
            device.sessions().map(|_| true).map_err(unavailable)
        })
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
        .join()
        .unwrap_or_else(|_| {
            Err(AudioError::WindowsAudioUnavailable(
                "the session meters' thread panicked".to_owned(),
            ))
        })
}

/// One direction's part of [`endpoint_list`], the active endpoints first.
fn list_endpoints(
    out: &mut String,
    direction: DeviceDirection,
    known: &[com::KnownEndpoint],
    defaults: &Defaults,
) {
    let _ = writeln!(
        out,
        "{}:",
        match direction {
            DeviceDirection::Output => "Playback",
            DeviceDirection::Input => "Recording",
        }
    );
    let mut known: Vec<_> = known.iter().collect();
    known.sort_by_key(|known| known.state);
    for com::KnownEndpoint {
        endpoint,
        state,
        listens,
    } in known
    {
        let state = match state {
            1 => "active",
            2 => "disabled",
            4 => "not present",
            8 => "unplugged",
            _ => "unknown state",
        };
        let _ = write!(out, "  {state}: {} {}", endpoint.label(), endpoint.id);
        for (role, name) in [
            (Role::Console, "default"),
            (Role::Multimedia, "default for multimedia"),
            (Role::Communications, "default for communications"),
        ] {
            if defaults.get(role) == Some(endpoint.id.as_str()) {
                let _ = write!(out, ", {name}");
            }
        }
        if *listens {
            let _ = write!(out, ", \"Listen to this device\" is on");
        }
        out.push('\n');
    }
}

impl crate::InstalledCables {
    /// The virtual cables among the active endpoints of both directions, read the way
    /// [`crate::wasapi_probe`] reads them: on a thread of its own, in the multithreaded apartment, so that the
    /// GUI's single-threaded one may ask. Read only: the endpoints' property stores, nothing else.
    ///
    /// # Errors
    /// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
    pub fn read() -> Result<Self, AudioError> {
        std::thread::Builder::new()
            .name("crossfx-cables".to_owned())
            .spawn(|| {
                let _apartment = com::Apartment::join()
                    .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
                let enumerator = com::Enumerator::new()
                    .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
                let mut all: Vec<Endpoint> = Vec::new();
                for direction in DeviceDirection::ALL {
                    all.extend(
                        enumerator.endpoints(direction).map_err(|error| {
                            AudioError::WindowsAudioUnavailable(error.message())
                        })?,
                    );
                }
                Ok(Self::among(&all))
            })
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
            .join()
            .unwrap_or_else(|_| {
                Err(AudioError::WindowsAudioUnavailable(
                    "the cables' thread panicked".to_owned(),
                ))
            })
    }
}

/// The sound mode's facts as the engine would read them, and the virtual playback devices each
/// entry would stand on: what `--self-test`'s `audio_mode` and mode-aware `virtual_device` checks
/// resolve on (the selector design §7.8). Read only, like [`crate::InstalledCables::read`]: the
/// endpoints' property stores, the configuration manager's devnodes and CrossFX's registry keys;
/// no client is opened and nothing is changed.
/// The capture APO ("CrossFX microphone") facts as the engine's capture probe reads them, for
/// `--self-test`'s `audio_input` check (1.2.1): independent of the render APO facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneProbe {
    /// The selected microphone and its capture eligibility.
    pub selected: crossfx_core::audio_mode::SelectedMicrophone,
    /// A capture registration waits for an Audiosrv restart.
    pub restart_pending: bool,
    /// Negative load verdict for the capture effect (the read-only probe has none).
    pub load_failed: bool,
    /// A capture registration (COM, list or pending) exists for the input APO.
    pub capture_registered: bool,
    /// A capture registration is pending its Audiosrv restart.
    pub capture_pending: bool,
    /// Windows 11 host.
    pub windows_11: bool,
    /// Native ARM64 host.
    pub arm64: bool,
    /// Installed setup/.msi copy.
    pub installed: bool,
    /// Smart App Control enforcing.
    pub smart_app_control: bool,
    /// This CrossFX runs outside the active console session.
    pub outside_console: bool,
}

impl Default for MicrophoneProbe {
    fn default() -> Self {
        Self {
            selected: crossfx_core::audio_mode::SelectedMicrophone::None,
            restart_pending: false,
            load_failed: false,
            capture_registered: false,
            capture_pending: false,
            windows_11: false,
            arm64: false,
            installed: false,
            smart_app_control: false,
            outside_console: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeProbe {
    /// The resolver's facts (`crossfx_core::audio_mode::resolve`).
    pub facts: crossfx_core::audio_mode::ModeFacts,
    /// The active playback endpoints a lane can stand on, by the name the Sound settings show,
    /// each with the entry it serves: CrossFX's own FxSound device, another program's, or a cable.
    pub devices: Vec<(String, crossfx_core::audio_mode::Entry)>,
    /// Every active playback endpoint, by name.
    pub playback: Vec<String>,
    /// The capture APO facts for the selected microphone, read separately from the render APO.
    pub microphone: MicrophoneProbe,
}

/// The microphone the capture APO is for among `all`: `wanted` where it is listed, else `default`
/// — and for a virtual device or a mixer's output, which no effect can be on, the real one the
/// lane's rules choose, as the engine has it (`Engine::capture_selected_microphone_id`). Without a
/// run's memory: that is the engine's own.
fn microphone_of(
    all: &[Endpoint],
    wanted: Option<&str>,
    default: Option<&str>,
    ranking: Vec<String>,
) -> Option<String> {
    let listed = |id: &str| {
        all.iter()
            .find(|endpoint| endpoint.direction == DeviceDirection::Input && endpoint.id == id)
    };
    let named = wanted
        .and_then(listed)
        .or_else(|| default.and_then(listed))?;
    if named.may_have_the_effect() {
        return Some(named.id.clone());
    }
    let real: Vec<_> = all
        .iter()
        .filter(|endpoint| endpoint.may_have_the_effect())
        .map(|endpoint| endpoint.to_device_info(0))
        .collect();
    let likeliest = likely::order(all, DeviceDirection::Input, |_| likely::Evidence::default());
    devices::choose_device(
        &real,
        DeviceDirection::Input,
        "",
        default
            .filter(|id| real.iter().any(|device| device.name == *id))
            .or(likeliest.first().map(String::as_str)),
        &[],
        &SelectionMemory::default(),
        &Preference {
            ranking,
            ..Preference::default()
        },
    )
    .ok()
    .map(|selection| selection.target)
}

impl ModeProbe {
    /// Read the facts, on a thread of its own in the multithreaded apartment, as
    /// [`crate::InstalledCables::read`] does.
    ///
    /// # Errors
    /// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
    pub fn read() -> Result<Self, AudioError> {
        Self::read_for_input(None, Vec::new())
    }

    /// Read the facts with `selected_input` as the selected microphone endpoint id (the settings'
    /// saved input device), or the Windows default microphone when absent or not listed; where
    /// that is a virtual cable, the microphone the input lane would choose, the devices ranked as
    /// `ranking` says ([`microphone_of`]).
    ///
    /// # Errors
    /// [`AudioError::WindowsAudioUnavailable`] when COM or the MMDevice API cannot be reached.
    pub fn read_for_input(
        selected_input: Option<&str>,
        ranking: Vec<String>,
    ) -> Result<Self, AudioError> {
        let wanted = selected_input
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        std::thread::Builder::new()
            .name("crossfx-modes".to_owned())
            .spawn(move || {
                let _apartment = com::Apartment::join()
                    .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
                let enumerator = com::Enumerator::new()
                    .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
                let mut all: Vec<Endpoint> = Vec::new();
                for direction in DeviceDirection::ALL {
                    all.extend(
                        enumerator.endpoints(direction).map_err(|error| {
                            AudioError::WindowsAudioUnavailable(error.message())
                        })?,
                    );
                }
                let scan = super::read_driver_scan(&enumerator, &all);
                // The console rule, as the engine reads it: outside the console session every
                // devnode's lane is the console user's CrossFX's.
                let console = com::session::is_console_session();
                let apo = super::apo::probe_apo_facts(&all, &scan.install, console);
                let mut facts = super::driver::facts(&all, &scan, |_| !console, apo.facts);
                facts.mode.outside_console = !console;
                let selected_id = microphone_of(
                    &all,
                    wanted.as_deref(),
                    enumerator.defaults(DeviceDirection::Input).main(),
                    ranking,
                );
                let capture = super::apo::probe_capture_facts(
                    &enumerator,
                    &all,
                    selected_id.as_deref(),
                    console,
                    &scan.install,
                );
                let microphone = MicrophoneProbe {
                    selected: capture
                        .selected
                        .unwrap_or(crossfx_core::audio_mode::SelectedMicrophone::None),
                    restart_pending: capture.restart_pending,
                    load_failed: false,
                    capture_registered: capture.com_ok
                        || !capture.listed.is_empty()
                        || !capture.registered.is_empty()
                        || !capture.missing_context.is_empty()
                        || capture.restart_pending,
                    capture_pending: capture.restart_pending,
                    windows_11: capture.windows_11,
                    arm64: capture.arm64,
                    installed: capture.installed,
                    smart_app_control: capture.smart_app_control,
                    outside_console: !capture.console,
                };
                Ok(Self::among(&all, facts.mode, &facts.owned, microphone))
            })
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?
            .join()
            .unwrap_or_else(|_| {
                Err(AudioError::WindowsAudioUnavailable(
                    "the sound mode's thread panicked".to_owned(),
                ))
            })
    }

    /// The probe of `endpoints` on `facts`, `owned` the endpoints of CrossFX's own working driver.
    fn among(
        endpoints: &[Endpoint],
        facts: crossfx_core::audio_mode::ModeFacts,
        owned: &[String],
        microphone: MicrophoneProbe,
    ) -> Self {
        use crossfx_core::audio_mode::Entry;
        let playback: Vec<&Endpoint> = endpoints
            .iter()
            .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
            .collect();
        let devices = playback
            .iter()
            .filter_map(|endpoint| {
                let entry = match endpoint.virtual_kind()? {
                    endpoints::VirtualKind::FxSound if owned.contains(&endpoint.id) => {
                        Entry::FxsoundCrossfx
                    }
                    endpoints::VirtualKind::FxSound => Entry::FxsoundOther,
                    _ => Entry::Cable,
                };
                Some((endpoint.label().to_owned(), entry))
            })
            .collect();
        Self {
            facts,
            devices,
            playback: playback
                .iter()
                .map(|endpoint| endpoint.label().to_owned())
                .collect(),
            microphone,
        }
    }
}

fn report() -> Result<String, AudioError> {
    let _apartment = com::Apartment::join()
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
    let enumerator = com::Enumerator::new()
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
    let mut all: Vec<Endpoint> = Vec::new();
    for direction in DeviceDirection::ALL {
        all.extend(
            enumerator
                .endpoints(direction)
                .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?,
        );
    }
    let defaults = [
        enumerator.defaults(DeviceDirection::Output),
        enumerator.defaults(DeviceDirection::Input),
    ];
    let mut out = String::new();
    let _ = writeln!(out, "CrossFX WASAPI probe (read only: nothing is changed)");
    // As though both lanes were on: what each would stand on is CrossFX's, every other endpoint a
    // device — a cable no lane would use among them.
    let plan = endpoints::plan_auto(&all, true, None, |_| false);
    let lanes: Vec<_> = [plan.output.as_ref(), plan.input.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    let crossfx_ids = endpoints::crossfx_endpoints(&all, &lanes);

    for (direction, defaults) in DeviceDirection::ALL.into_iter().zip(&defaults) {
        let _ = writeln!(
            out,
            "\n{} endpoints:",
            match direction {
                DeviceDirection::Output => "Playback",
                DeviceDirection::Input => "Recording",
            }
        );
        for endpoint in all
            .iter()
            .filter(|endpoint| endpoint.direction == direction)
        {
            describe(&mut out, &enumerator, endpoint, defaults, &crossfx_ids);
        }
        let _ = writeln!(
            out,
            "  defaults: console {}, multimedia {}, communications {}",
            name_of(&all, defaults.get(Role::Console)),
            name_of(&all, defaults.get(Role::Multimedia)),
            name_of(&all, defaults.get(Role::Communications)),
        );
    }

    let _ = writeln!(out, "\nVirtual devices:");
    match plan.output.as_ref() {
        Some(device) => {
            let _ = writeln!(out, "  output lane: {} ({:?})", device.name, device.kind);
            if let Ok(device_handle) = enumerator.device(&device.render) {
                if let Ok(mix) = device_handle.mix_format() {
                    match StreamFormat::for_loopback(&mix) {
                        Some(format) => {
                            let _ = writeln!(
                                out,
                                "    loopback at {} Hz, {} ch, layout {}{}",
                                format.rate,
                                format.channels,
                                format.layout().to_property_value(),
                                if format.is(&mix) {
                                    ", the mix format itself"
                                } else {
                                    ", converted by the engine"
                                }
                            );
                        }
                        None => {
                            let _ = writeln!(out, "    no format the chain runs at");
                        }
                    }
                }
                match device_handle.volume_levels() {
                    Ok((scalar, decibels, muted, hardware)) => {
                        let _ = writeln!(
                            out,
                            "    its volume: {:.0} % ({decibels:.1} dB){}, hardware support {hardware:#x}: \
                             the lane would play at {:.3}",
                            scalar * 100.0,
                            if muted { ", muted" } else { "" },
                            com::gain_of(muted, scalar, decibels)
                        );
                    }
                    Err(error) => {
                        let _ = writeln!(out, "    no volume control: {error}");
                    }
                }
            }
        }
        None => {
            let _ = writeln!(
                out,
                "  output lane: none: {} (install FxSound's driver or a virtual cable)",
                AudioError::NoVirtualDevice
            );
        }
    }
    match plan.input.as_ref() {
        Some(device) => {
            let _ = writeln!(
                out,
                "  input lane: plays into {} ({:?}); applications record from {}",
                device.name,
                device.kind,
                name_of(&all, device.capture.as_deref())
            );
        }
        None => {
            let _ = writeln!(
                out,
                "  input lane: none: {} (it needs a cable the speakers' lane does not stand on)",
                AudioError::NoVirtualInputDevice
            );
        }
    }

    // What the device rules would choose with nothing remembered and nothing ranked.
    let infos: Vec<_> = all
        .iter()
        .enumerate()
        .filter(|(_, endpoint)| endpoints::is_offered(endpoint, &crossfx_ids))
        .map(|(index, endpoint)| endpoint.to_device_info(index as u32))
        .collect();
    for (direction, defaults) in DeviceDirection::ALL.into_iter().zip(&defaults) {
        let ours = plan
            .get(direction)
            .and_then(|device| device.default_endpoint(direction))
            .unwrap_or_default();
        let choice = devices::choose_device(
            &infos,
            direction,
            ours,
            defaults.main(),
            &[],
            &SelectionMemory::default(),
            &Preference::default(),
        );
        let _ = writeln!(
            out,
            "  the {} lane's rules, with nothing remembered, choose: {}",
            direction.key(),
            match &choice {
                Ok(selection) => name_of(&all, Some(&selection.target)),
                Err(error) => error.to_string(),
            }
        );
    }

    let _ = writeln!(out, "\nThe default-device policy (IPolicyConfig):");
    match com::PolicyConfig::new() {
        Ok(policy) => {
            let _ = writeln!(out, "  the class answers with the interface");
            let checked = all.iter().find_map(|endpoint| {
                let through_policy = policy.mix_format(&endpoint.id).ok()?;
                let through_client = enumerator.device(&endpoint.id).ok()?.mix_format().ok()?;
                Some((endpoint, through_policy, through_client))
            });
            match checked {
                Some((endpoint, through_policy, through_client)) => {
                    let _ = writeln!(
                        out,
                        "  GetMixFormat through it on {}: {}; through IAudioClient: {}: {}",
                        endpoint.label(),
                        format_of(&through_policy),
                        format_of(&through_client),
                        if through_policy == through_client {
                            "the same, so the vtable is laid out as declared"
                        } else {
                            "different: the vtable is not what it is declared to be"
                        }
                    );
                }
                None => {
                    let _ = writeln!(out, "  no endpoint to check its layout on");
                }
            }
        }
        Err(error) => {
            let _ = writeln!(out, "  not there: {error}");
        }
    }

    let _ = writeln!(
        out,
        "\nCrossFX's record of the defaults it holds (a run killed leaves it):"
    );
    let record = super::record::Record::of_user().read();
    for ((direction, endpoint), defaults) in record.claimed.iter().zip(&defaults) {
        let _ = writeln!(
            out,
            "  {} lane: {}",
            direction.key(),
            match endpoint {
                Some(endpoint) => format!(
                    "{}{}",
                    name_of(&all, Some(endpoint)),
                    if defaults.any_is(endpoint) {
                        ", still a default"
                    } else {
                        ", a default no more"
                    }
                ),
                None => "nothing".to_owned(),
            }
        );
    }
    let _ = writeln!(
        out,
        "\nThe defaults the user put on a virtual cable themselves, as the record keeps them:"
    );
    let mut none = true;
    for ((direction, users), defaults) in record.users.iter().zip(&defaults) {
        for role in Role::ALL {
            let Some(cable) = users.get(role) else {
                continue;
            };
            none = false;
            let _ = writeln!(
                out,
                "  {} {role:?}: {}{}",
                direction.key(),
                name_of(&all, Some(cable)),
                if defaults.get(role) == Some(cable) {
                    ", still the default"
                } else {
                    ", the default no more"
                }
            );
        }
    }
    if none {
        let _ = writeln!(out, "  none");
    }

    let _ = writeln!(out, "\nThe original FxSound:");
    let processes = com::processes();
    match original::find(&processes) {
        Some(process) => {
            let _ = writeln!(
                out,
                "  running: {} (process {}): the output lane would stand aside",
                process.image.as_deref().unwrap_or(&process.exe),
                process.pid
            );
        }
        None => {
            let _ = writeln!(out, "  not running");
        }
    }
    Ok(out)
}

/// One endpoint's lines of the report.
fn describe(
    out: &mut String,
    enumerator: &com::Enumerator,
    endpoint: &Endpoint,
    defaults: &Defaults,
    ours: &[String],
) {
    let roles: Vec<&str> = Role::ALL
        .into_iter()
        .filter(|&role| defaults.get(role) == Some(endpoint.id.as_str()))
        .map(|role| match role {
            Role::Console => "console",
            Role::Multimedia => "multimedia",
            Role::Communications => "communications",
        })
        .collect();
    let _ = writeln!(
        out,
        "  * {}{}",
        endpoint.label(),
        if roles.is_empty() {
            String::new()
        } else {
            format!("  [default: {}]", roles.join(", "))
        }
    );
    let _ = writeln!(out, "      id: {}", endpoint.id);
    let _ = writeln!(
        out,
        "      device {:?}, adapter {:?}, bus {:?}, form factor {}, container {}",
        endpoint.description,
        endpoint.interface_name,
        endpoint.enumerator,
        endpoint.form_factor().key(),
        endpoint.container.as_deref().unwrap_or("none")
    );
    match enumerator
        .device(&endpoint.id)
        .and_then(|device| device.mix_format())
    {
        Ok(mix) => {
            let _ = writeln!(out, "      mix format: {}", format_of(&mix));
        }
        Err(error) => {
            let _ = writeln!(out, "      mix format: unreadable ({error})");
        }
    }
    let _ = writeln!(
        out,
        "      {}",
        match endpoint.virtual_kind() {
            Some(kind) if !endpoints::is_offered(endpoint, ours) => {
                format!("virtual device ({kind:?}): CrossFX's, never offered")
            }
            Some(kind) => format!("virtual device ({kind:?}), no lane's: offered as a device"),
            None => format!(
                "offered as an {}",
                match endpoint.direction {
                    DeviceDirection::Output => "output",
                    DeviceDirection::Input => "input",
                }
            ),
        }
    );
}

fn format_of(mix: &MixFormat) -> String {
    format!(
        "{} Hz, {} ch, {}-bit {}, layout {}",
        mix.rate,
        mix.channels,
        mix.bits,
        if mix.is_float32() { "float" } else { "integer" },
        mix.layout().to_property_value()
    )
}

/// An endpoint ID as the report names it: the endpoint's name, or the ID of one not listed.
fn name_of(all: &[Endpoint], id: Option<&str>) -> String {
    match id {
        None => "none".to_owned(),
        Some(id) => all
            .iter()
            .find(|endpoint| endpoint.id == id)
            .map_or_else(|| id.to_owned(), |endpoint| endpoint.label().to_owned()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_self_tests_microphone_is_never_a_cable() {
        use super::microphone_of;
        use crate::wasapi::endpoints::tests::{
            cable, microphone, mixer_output, software_microphone,
        };
        let [_, cable_out] = cable();
        let mic = microphone();
        // Nor VoiceMeeter's mix; a program's microphone it does not know is named as it is.
        let (mixer, software) = (mixer_output(), software_microphone());
        let all = [mixer.clone(), software.clone(), mic.clone()];
        for (wanted, default, expected) in [
            (None, &mixer, Some(&mic)),
            (Some(&mixer), &mic, Some(&mic)),
            (None, &software, Some(&software)),
            (Some(&software), &mixer, Some(&software)),
        ] {
            let wanted = wanted.map(|endpoint: &super::Endpoint| endpoint.id.as_str());
            assert_eq!(
                microphone_of(&all, wanted, Some(&default.id), vec![mic.id.clone()]),
                expected.map(|endpoint| endpoint.id.clone()),
                "{wanted:?} {}",
                default.id
            );
        }
        let alone = std::slice::from_ref(&mixer);
        assert_eq!(
            microphone_of(alone, None, Some(&mixer.id), Vec::new()),
            None
        );
        let both = [cable_out.clone(), mic.clone()];
        let (cable_id, mic_id) = (Some(cable_out.id.as_str()), Some(mic.id.as_str()));
        for (wanted, default) in [
            (cable_id, cable_id),
            (cable_id, mic_id),
            (None, cable_id),
            (None, mic_id),
            (mic_id, cable_id),
        ] {
            assert_eq!(
                microphone_of(&both, wanted, default, Vec::new()).as_deref(),
                mic_id,
                "{wanted:?} {default:?}"
            );
        }
        assert_eq!(
            microphone_of(
                std::slice::from_ref(&cable_out),
                cable_id,
                cable_id,
                Vec::new()
            ),
            None
        );
    }

    #[test]
    fn the_endpoint_list_is_read_and_has_both_directions() {
        match super::endpoint_list() {
            Ok(list) => {
                println!("{list}");
                assert!(list.starts_with("Playback:\n") && list.contains("\nRecording:\n"));
            }
            Err(crate::AudioError::WindowsAudioUnavailable(why)) => {
                eprintln!("skipping: the Windows audio service cannot be reached: {why}");
            }
            Err(other) => panic!("the endpoints are not listed: {other}"),
        }
    }

    #[test]
    fn the_installed_cables_are_read_without_changing_anything() {
        // Whatever this machine has: the read answers, and answers the same twice. A CI runner
        // may have no audio service, as `live`'s tests allow for: then there is nothing to read.
        let first = match crate::InstalledCables::read() {
            Ok(first) => first,
            Err(crate::AudioError::WindowsAudioUnavailable(why)) => {
                eprintln!("skipping: the Windows audio service cannot be reached: {why}");
                return;
            }
            Err(other) => panic!("the endpoints are not listed: {other}"),
        };
        assert_eq!(crate::InstalledCables::read().ok(), Some(first));
    }
}
