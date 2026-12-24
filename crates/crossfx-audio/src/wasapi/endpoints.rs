//! The endpoints the MMDevice API reports, and what each one is to CrossFX: a real device the user
//! can pick, or a virtual one a lane stands on.
//!
//! Pure: [`Endpoint`] is plain data read out of an endpoint's property store
//! (`super::com::Enumerator::endpoints`), and everything here is a function of a list of them, so
//! the rules are tested against endpoints written out by hand rather than against the machine the
//! tests run on.
//!
//! # The virtual devices
//!
//! FxSound for Windows ships a kernel driver, "FxSound Audio Enhancer", whose one playback
//! endpoint, "FxSound Speakers", is what it makes every application play into
//! (`docs/spec/12-audio-io.md` §1, §6). CrossFX stands on that driver too — the copy CrossFX's setup
//! installed (item 3.4), or the original FxSound's own, when the original is (or was) installed —
//! and otherwise on a
//! virtual cable — VB-Audio's, or Eugene Muzychenko's Virtual Audio Cable. FxSound's driver is
//! found first by the endpoint's parent devnode (`super::com::cfgmgr`): its bound service, else its
//! hardware or compatible ids (`crossfx_core::fxvad::classify`; the driver design §4.3) — so that a
//! devnode bound to another service is no FxSound driver whatever its endpoint is called, and the
//! driver's endpoint renamed is still found. Where the parent cannot be read or says nothing, and
//! for the cables always, each is found the way the original finds its own, by name and never by a
//! GUID: the original matches the substring
//! `"FxSound Audio Enhancer"` in the friendly name (`sndDevices_GetAll.cpp:238-247`), because
//! Windows may put `"2- "` in front of a second device of the same name, and so does
//! [`Endpoint::virtual_kind`]. A cable is recognised by its adapter's name
//! (`PKEY_DeviceInterface_FriendlyName`), which the cable's driver sets and Windows never
//! translates, unlike the endpoints' own names ("Динамики", "Lautsprecher") — with the number
//! Windows puts in front of a second instance taken off first, so that "2- VB-Audio Virtual
//! Cable", a VB-Cable installed again beside the first, is a cable as much as the first is.
//!
//! A name proves nothing on a bus where the device names itself: a USB device's product string and
//! a Bluetooth device's advertised name are whatever its maker — or whoever built it — wrote there.
//! A gadget calling itself "FxSound Audio Enhancer" or "VB-Audio Virtual Cable" would otherwise be
//! made the default for every application, captured, and hidden from the device list, its sound
//! played on to the speakers so that nothing sounds wrong. No virtual device sits on such a bus —
//! a driver with no hardware is enumerated by the system (`ROOT`, or a software device) — so an
//! endpoint on one is never virtual, whatever it calls itself ([`Endpoint::on_hardware_bus`]).
//!
//! The output lane needs one playback endpoint: applications play into it, and the lane captures
//! it with WASAPI loopback. The input lane needs a cable: it plays the processed microphone into
//! the cable's playback side, and applications record it from the cable's recording side — its
//! twin ([`capture_twin`]). FxSound's driver has no such twin: its recording endpoints
//! ("Microphone", "Internal AUX", "MIDI") are the driver sample's own, not a loop of its speakers.
//! So the input lane needs a cable of its own, distinct from the output lane's ([`plan`]).
//!
//! What is CrossFX's, in the sense `crate::is_crossfx_node` gives a node of the Linux engine —
//! never a device to pick — is every endpoint of FxSound's driver, and both sides of a cable a lane
//! stands on ([`crossfx_endpoints`], [`is_offered`]). Offered as an output, the device the output
//! lane captures would have it play into what it captures; a cable's recording side offered as a
//! microphone, the input lane record what it plays. A cable no lane stands on is offered like any
//! other device, as every endpoint but its driver's own is to the original
//! (`docs/spec/12-audio-io.md` §5, pass 2), and flagged as a cable
//! ([`crossfx_core::AudioDevice::is_virtual`]), which the app moves no lane to by itself. A user
//! who plays into "CABLE Input" for a streaming program and picks it in CrossFX has the output lane
//! play into it, and the default given back there; one who makes it the system's default while
//! CrossFX runs has the lane follow it there while the lane follows the system's default, and
//! while a ranking decides the lane's device has the default left theirs, on the cable, through
//! the run and after it. Either way the cable is theirs (`super`, "Whose default it is") — and the
//! engine's device rules come to a cable only where the user chose it, never as a device just
//! added, as the first one there is, or for being the default Windows gave it as it was installed
//! (`super::Engine::device_infos`). Nor does the input lane take a cable the user has in use — a
//! default of theirs on either side, or the device the output lane plays to — while another will do
//! ([`plan`]): the microphone mixed into what they route through it would be theirs to hear.

use crossfx_core::audio_mode::{DriverState, Entry, ModeFacts};
use crossfx_core::cable_names::{self, VbAudio, without_instance_number};
use crossfx_core::fxvad::{self, Classification, DeviceFacts};
use crossfx_core::{AudioDevice, DeviceDirection};

use crate::devices::{BluezFacts, ChannelMap, DeviceInfo, FormFactor};

/// One active endpoint, as its property store describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    /// The endpoint ID string (`IMMDevice::GetId`): the stable identity, what the settings keep and
    /// what [`AudioDevice::name`] carries — the analogue of a PipeWire `node.name`.
    pub(crate) id: String,
    /// Render endpoints are outputs, capture endpoints inputs.
    pub(crate) direction: DeviceDirection,
    /// `PKEY_Device_FriendlyName`: "Speakers (Realtek(R) Audio)", what the device list shows.
    pub(crate) friendly_name: String,
    /// `PKEY_Device_DeviceDesc`: "Speakers".
    pub(crate) description: String,
    /// `PKEY_DeviceInterface_FriendlyName`: the adapter, "Realtek(R) Audio".
    pub(crate) interface_name: String,
    /// The adapter's name CrossFX took away at the user's wish (`super::cable_names`), by its own
    /// journal: what the endpoint is still known by.
    pub(crate) adapter_was: Option<String>,
    /// `PKEY_Device_EnumeratorName`: the bus the device is on — `HDAUDIO`, `USB`, `BTHENUM`
    /// (Bluetooth A2DP), `BTHHFENUM` (Bluetooth hands-free), `ROOT` (a software device).
    pub(crate) enumerator: String,
    /// `PKEY_Device_ContainerId`: the physical device the endpoint belongs to, shared by every
    /// endpoint of one headset.
    pub(crate) container: Option<String>,
    /// `PKEY_AudioEndpoint_FormFactor`, an `EndpointFormFactor`.
    pub(crate) form_factor: Option<u32>,
    /// `PKEY_AudioEndpoint_JackSubType`, the `KSNODETYPE_*` of the pin behind it, as
    /// "{DFF21BE5-…}"; empty when the store has none.
    pub(crate) jack_subtype: String,
    /// The endpoint's parent devnode — the driver's — as the configuration manager gives it
    /// (`super::cfgmgr`): what [`Endpoint::fxsound_driver`] classifies it by, service first.
    /// `None` when it could not be read, and the names alone decide, as in 1.0.
    pub(crate) parent: Option<Parent>,
}

/// An endpoint's parent devnode, read without elevation (`CM_Locate_DevNodeW` on
/// `SWD\MMDEVAPI\<endpoint id>`, then `CM_Get_Parent`): the facts the classifier of the driver
/// (`crossfx_core::fxvad::classify`) decides on (the driver design §4.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Parent {
    /// Its device instance id, `ROOT\MEDIA\0000`.
    pub(crate) instance_id: String,
    /// `DEVPKEY_Device_Service`, when a service is bound.
    pub(crate) service: Option<String>,
    /// `DEVPKEY_Device_HardwareIds`.
    pub(crate) hardware_ids: Vec<String>,
    /// `DEVPKEY_Device_CompatibleIds`.
    pub(crate) compatible_ids: Vec<String>,
    /// The devnode is started without a problem (`CM_Get_DevNode_Status`: problem 0).
    pub(crate) working: bool,
}

/// What kind of virtual device an endpoint belongs to, best first: the order a lane prefers them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum VirtualKind {
    /// FxSound's own driver, "FxSound Audio Enhancer", which the original installs — and "DFX
    /// Audio Enhancer", the name it had before (`sndDevices.h:52`). Playback only.
    FxSound,
    /// VB-Audio Virtual Cable: "CABLE Input" and "CABLE Output".
    VbCable,
    /// VB-Audio's other cables: A to D, and the Hi-Fi Cable.
    VbAudioCable,
    /// Virtual Audio Cable, Eugene Muzychenko's: "Line 1", "Line 2"…
    VirtualAudioCable,
}

impl VirtualKind {
    /// Whether the device has a recording side that records what its playback side plays: what
    /// the input lane needs. FxSound's driver does not.
    pub(crate) const fn is_cable(self) -> bool {
        match self {
            Self::FxSound => false,
            Self::VbCable | Self::VbAudioCable | Self::VirtualAudioCable => true,
        }
    }
}

/// The buses a physical device is on (`PKEY_Device_EnumeratorName`): USB, the HD Audio bus, PCI,
/// Intel's audio DSP bus, ACPI and FireWire — and Bluetooth's, which [`Endpoint::is_bluetooth`]
/// knows. No virtual device is enumerated on any of them (module docs, "The virtual devices").
const HARDWARE_BUSES: [&str; 6] = ["USB", "HDAUDIO", "PCI", "INTELAUDIO", "ACPI", "1394"];

/// The cable an adapter's name, in lower case, says it is.
fn cable_adapter(adapter: &str) -> Option<VirtualKind> {
    // Only here, where the name is matched: the adapter's name as Windows gives it, number
    // and all, is what tells one instance's twin from another's (`capture_twin`).
    match cable_names::vb_audio(adapter) {
        Some(VbAudio::Cable) => return Some(VirtualKind::VbCable),
        Some(VbAudio::Other) => return Some(VirtualKind::VbAudioCable),
        None => {}
    }
    let adapter = without_instance_number(adapter.trim());
    (adapter == "virtual audio cable" || adapter.starts_with("virtual audio cable "))
        .then_some(VirtualKind::VirtualAudioCable)
}

/// The adapter an endpoint's friendly name, in lower case, ends with in brackets:
/// "cable input (vb-audio virtual cable)".
fn adapter_in_brackets(friendly: &str) -> &str {
    friendly
        .rsplit_once('(')
        .map(|(_, inside)| inside.trim_end_matches(')').trim())
        .unwrap_or_default()
}

/// Whether `friendly`, the name the Sound settings show, is a virtual cable's: all there is to
/// tell by for a device that is not there any more, whose name the settings still have. The names
/// CrossFX gives a cable are, too, with its adapter's or without.
#[must_use]
pub fn is_cable_name(friendly: &str) -> bool {
    cable_adapter(adapter_in_brackets(&friendly.to_lowercase())).is_some()
        || cable_names::is_our_label(friendly)
}

impl Endpoint {
    /// Which virtual device this endpoint is part of, if any (module docs, "The virtual devices").
    pub(crate) fn virtual_kind(&self) -> Option<VirtualKind> {
        // FxSound's driver by the classifier: the parent devnode's bound service first, its ids
        // second, the names last — CrossFX 1.0's rule, never on a hardware bus (the driver design
        // §4.3). A devnode bound to another service is no FxSound driver whatever it is called.
        if self.fxsound_driver().is_some() {
            return Some(VirtualKind::FxSound);
        }
        if self.on_hardware_bus() {
            return None;
        }
        // The adapter's name is not always there ([`Self::adapter`]), and only VB-CABLE's own ids
        // are known: they add what the name does not say, and never speak against it.
        cable_adapter(&self.adapter_in_lower_case()).or_else(|| {
            let parent = self.parent.as_ref()?;
            cable_names::is_vb_cable(parent.service.as_deref(), &parent.hardware_ids)
                .then_some(VirtualKind::VbCable)
        })
    }

    /// The adapter's name, as it was where CrossFX took it away.
    pub(crate) fn adapter(&self) -> &str {
        self.adapter_was.as_deref().unwrap_or(&self.interface_name)
    }

    /// What two cables of a kind are put in order by: the adapter's name, a second device of the
    /// same name ("2- VB-Audio Virtual Cable") after the first.
    fn adapter_order(&self) -> (&str, &str) {
        let adapter = self.adapter().trim();
        let name = without_instance_number(adapter);
        (name, adapter.strip_suffix(name).unwrap_or_default())
    }

    /// The adapter's name, in lower case.
    fn adapter_in_lower_case(&self) -> String {
        let adapter = self.adapter().to_lowercase();
        if adapter.is_empty() {
            // An endpoint whose adapter says nothing is named after it in brackets.
            adapter_in_brackets(&self.friendly_name.to_lowercase()).to_owned()
        } else {
            adapter
        }
    }

    /// Whether this is what programs record from VoiceMeeter: its mix, not a microphone.
    ///
    /// A lane through a cable takes it for a device like any other, and so does
    /// [`Self::virtual_kind`]: the user mixes there what they want processed. But no effect of
    /// Windows can be on it, and with VoiceMeeter in use it is the default recording device,
    /// beside the real microphone the effect is for. Known by its name alone: another program's
    /// microphone that is on no hardware bus may be the only one its user speaks into, and is
    /// said to be one no effect can be on, not passed over.
    pub(crate) fn is_mixer_output(&self) -> bool {
        self.direction == DeviceDirection::Input
            && !self.on_hardware_bus()
            && without_instance_number(self.adapter_in_lower_case().trim())
                .starts_with("vb-audio voicemeeter")
    }

    /// Whether the microphone's effect may be meant for this endpoint: a recording device that is
    /// no virtual device's and no mixer's.
    pub(crate) fn may_have_the_effect(&self) -> bool {
        self.direction == DeviceDirection::Input
            && self.virtual_kind().is_none()
            && !self.is_mixer_output()
    }

    /// Whether this endpoint is one of FxSound LLC's drivers', and on what fact
    /// (`crossfx_core::fxvad::classify`): its parent devnode's service or ids where they were read,
    /// else — and where they say nothing — its names.
    pub(crate) fn fxsound_driver(&self) -> Option<Classification> {
        let parent = self.parent.as_ref();
        fxvad::classify(&DeviceFacts {
            service: parent.and_then(|parent| parent.service.as_deref()),
            hardware_ids: parent.map_or(&[], |parent| parent.hardware_ids.as_slice()),
            compatible_ids: parent.map_or(&[], |parent| parent.compatible_ids.as_slice()),
            friendly_name: &self.friendly_name,
            adapter_name: &self.interface_name,
            on_hardware_bus: self.on_hardware_bus(),
        })
    }

    /// Whether this is a cable's sixteen-channel way in: "CABLE In 16ch", or CrossFX's name for it.
    fn is_16ch(&self) -> bool {
        self.label().to_ascii_lowercase().contains("16ch")
    }

    /// The instance id of the endpoint's parent devnode, when it was read.
    pub(crate) fn devnode(&self) -> Option<&str> {
        self.parent
            .as_ref()
            .map(|parent| parent.instance_id.as_str())
            .filter(|id| !id.is_empty())
    }

    /// Whether the endpoint is a Bluetooth device's: on the A2DP or the hands-free enumerator, or
    /// LE audio's.
    pub(crate) fn is_bluetooth(&self) -> bool {
        let enumerator = self.enumerator.to_ascii_uppercase();
        enumerator.starts_with("BTH") || enumerator == "BLUETOOTHLEDEVICE"
    }

    /// Whether this is the microphone array in a laptop's lid or a tablet: an array on the sound
    /// card's own bus. A jack on that card is a plain microphone, and an array on USB a webcam's or
    /// a conference speaker's.
    pub(crate) fn is_built_in_array(&self) -> bool {
        // KSNODETYPE_MICROPHONE_ARRAY and KSNODETYPE_PROCESSING_MICROPHONE_ARRAY.
        const ARRAYS: [&str; 2] = [
            "{DFF21BE5-F70F-11D0-B917-00A0C9223196}",
            "{DFF21BE6-F70F-11D0-B917-00A0C9223196}",
        ];
        let is = |names: &[&str], text: &str| {
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(text.trim()))
        };
        self.direction == DeviceDirection::Input
            && is(&ARRAYS, &self.jack_subtype)
            && is(&["HDAUDIO", "INTELAUDIO", "ACPI"], &self.enumerator)
    }

    /// Whether the endpoint is on a bus physical devices are on ([`HARDWARE_BUSES`], Bluetooth's),
    /// where the names it carries may be the device's own say-so: never a virtual device's (module
    /// docs, "The virtual devices"). An endpoint whose store names no bus is not taken to be on
    /// one: a virtual device's may say nothing.
    pub(crate) fn on_hardware_bus(&self) -> bool {
        let bus = self.enumerator.trim().to_ascii_uppercase();
        self.is_bluetooth() || HARDWARE_BUSES.contains(&bus.as_str())
    }

    /// How the GUI should picture the endpoint: the eleven `EndpointFormFactor`s are exactly the
    /// eleven [`FormFactor`]s (`sndDevices_GetAll.cpp:198-208`), and an input that says it is
    /// speakers or nothing is a microphone, as on Linux.
    pub(crate) fn form_factor(&self) -> FormFactor {
        let form = match self.form_factor {
            Some(0) => FormFactor::NetworkDevice,
            Some(1) => FormFactor::Speakers,
            Some(2) => FormFactor::LineLevel,
            Some(3) => FormFactor::Headphones,
            Some(4) => FormFactor::Microphone,
            Some(5) => FormFactor::Headset,
            Some(6) => FormFactor::Handset,
            Some(7) => FormFactor::DigitalPassthrough,
            Some(8) => FormFactor::Spdif,
            Some(9) => FormFactor::Hdmi,
            _ => FormFactor::Unknown,
        };
        match (self.direction, form) {
            (DeviceDirection::Input, FormFactor::Speakers | FormFactor::Unknown) => {
                FormFactor::Microphone
            }
            (_, form) => form,
        }
    }

    /// What the GUI is told about the endpoint, `id` being the runtime handle the engine gave it.
    /// `default` is the current default endpoint of its direction. A cable is told as one
    /// ([`AudioDevice::is_virtual`]): offered, but no device the app moves a lane to by itself.
    pub(crate) fn to_audio_device(&self, id: u32, default: Option<&str>) -> AudioDevice {
        AudioDevice {
            id,
            name: self.id.clone(),
            description: self.label().to_owned(),
            is_default: default == Some(self.id.as_str()),
            direction: self.direction,
            form_factor: self.form_factor().key().to_owned(),
            is_virtual: self.virtual_kind().is_some(),
        }
    }

    /// The name to show: the friendly name, or the description, or the ID when the store has
    /// neither — the original labelled such a device "Unknown" (`sndDevices_GetAll.cpp:260-262`),
    /// which says less than the ID does.
    pub(crate) fn label(&self) -> &str {
        [&self.friendly_name, &self.description, &self.id]
            .into_iter()
            .find(|name| !name.is_empty())
            .map_or("", |name| name.as_str())
    }

    /// The endpoint as the device rules see a device (`crate::devices`): named by its ID, heard
    /// whenever it is active — which is all an enumeration of active endpoints lists.
    pub(crate) fn to_device_info(&self, id: u32) -> DeviceInfo {
        DeviceInfo {
            object_id: id,
            object_serial: None,
            card_id: None,
            profile_device: None,
            available: true,
            bluez_address: None,
            name: self.id.clone(),
            description: self.label().to_owned(),
            nick: if self.description.is_empty() {
                self.label().to_owned()
            } else {
                self.description.clone()
            },
            channels: 0,
            rate: None,
            bluez_headset: false,
            bluez: BluezFacts::default(),
            positions: ChannelMap::default_for(2),
            form_factor: self.form_factor(),
            direction: self.direction,
            virtual_source: false,
        }
    }
}

/// Whether an endpoint is offered to the user as a device to pick: every one that is not among
/// `ours`, CrossFX's own endpoints ([`crossfx_endpoints`]; module docs).
pub(crate) fn is_offered(endpoint: &Endpoint, ours: &[String]) -> bool {
    !ours.contains(&endpoint.id)
}

/// CrossFX's own endpoints among `endpoints`, never a device to pick: every endpoint of the
/// original FxSound's driver, and both sides of each of `lanes` — the virtual devices the lanes
/// stand on (module docs).
pub(crate) fn crossfx_endpoints(endpoints: &[Endpoint], lanes: &[&VirtualDevice]) -> Vec<String> {
    let mut ours: Vec<String> = endpoints
        .iter()
        .filter(|endpoint| endpoint.virtual_kind() == Some(VirtualKind::FxSound))
        .map(|endpoint| endpoint.id.clone())
        .collect();
    for device in lanes {
        ours.extend(device_of(&device.render, endpoints));
        ours.extend(device.capture.iter().cloned());
    }
    ours.sort();
    ours.dedup();
    ours
}

/// The endpoints of the virtual device `id` is a side of: a cable's playback side and its
/// recording side ([`capture_twin`]), whichever of the two `id` is — or `id` alone, for an endpoint
/// that is neither, or is not listed.
pub(crate) fn device_of(id: &str, endpoints: &[Endpoint]) -> Vec<String> {
    let Some(endpoint) = endpoints.iter().find(|endpoint| endpoint.id == id) else {
        return vec![id.to_owned()];
    };
    let mut sides = vec![id.to_owned()];
    match endpoint.direction {
        DeviceDirection::Output => {
            sides.extend(capture_twin(endpoint, endpoints).map(|twin| twin.id.clone()));
        }
        DeviceDirection::Input => sides.extend(
            endpoints
                .iter()
                .filter(|render| render.direction == DeviceDirection::Output)
                .filter(|render| capture_twin(render, endpoints).is_some_and(|twin| twin.id == id))
                .map(|render| render.id.clone()),
        ),
    }
    sides
}

/// The recording side of the cable whose playback side is `render`: the recording endpoint of the
/// same kind and the same adapter — and, when the adapter has several (Virtual Audio Cable's
/// lines share one), of the same description too. `None` for FxSound's driver, whose recording
/// endpoints record nothing it plays, and for a cable whose recording side is disabled.
pub(crate) fn capture_twin<'a>(
    render: &Endpoint,
    endpoints: &'a [Endpoint],
) -> Option<&'a Endpoint> {
    let kind = render.virtual_kind().filter(|kind| kind.is_cable())?;
    let same_adapter: Vec<&Endpoint> = endpoints
        .iter()
        .filter(|endpoint| {
            endpoint.direction == DeviceDirection::Input
                && endpoint.virtual_kind() == Some(kind)
                && endpoint.adapter().eq_ignore_ascii_case(render.adapter())
        })
        .collect();
    match same_adapter.as_slice() {
        [one] => Some(one),
        several => several.iter().copied().find(|endpoint| {
            endpoint
                .description
                .eq_ignore_ascii_case(&render.description)
        }),
    }
}

/// A virtual device a lane stands on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VirtualDevice {
    pub(crate) kind: VirtualKind,
    /// The playback endpoint: what applications play into, for the output lane; what the input
    /// lane plays into.
    pub(crate) render: String,
    /// Its name, for the log.
    pub(crate) name: String,
    /// The recording endpoint applications record the input lane from: a cable's twin. `None` for
    /// the output lane's device, whose recording side nothing uses.
    pub(crate) capture: Option<String>,
}

impl VirtualDevice {
    /// The endpoint whose default the lane of `direction` takes: the playback side for the output
    /// lane, the recording side for the input lane.
    pub(crate) fn default_endpoint(&self, direction: DeviceDirection) -> Option<&str> {
        match direction {
            DeviceDirection::Output => Some(&self.render),
            DeviceDirection::Input => self.capture.as_deref(),
        }
    }
}

/// Which virtual device each lane stands on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct VirtualPlan {
    pub(crate) output: Option<VirtualDevice>,
    pub(crate) input: Option<VirtualDevice>,
    /// The input lane has no cable only because the ones it could take are in the user's use: a
    /// cable is there that the output lane does not stand on, and a default of theirs is on it, or
    /// the output lane plays into it ([`plan`]'s `in_use`). What the lane says then is not that
    /// there is none, but that it is in use (`crate::AudioError::VirtualInputDeviceInUse`).
    pub(crate) input_in_use: bool,
}

impl VirtualPlan {
    pub(crate) const fn get(&self, direction: DeviceDirection) -> Option<&VirtualDevice> {
        match direction {
            DeviceDirection::Output => self.output.as_ref(),
            DeviceDirection::Input => self.input.as_ref(),
        }
    }
}

/// Which virtual endpoints the output lane may stand on: the effective sound mode's (the selector
/// design §7.6, the driver design §4.4). An FxSound endpoint belongs to entry 3 when it is on the
/// devnode CrossFX owns — the ids listed — and to entry 4 otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputKinds<'a> {
    /// Entry 3: the FxSound endpoints of the devnode CrossFX owns while it works, these ids.
    CrossfxDriver(&'a [String]),
    /// Entry 4: every FxSound endpoint but these ids — every endpoint of a devnode CrossFX owns,
    /// whatever that devnode's state.
    OtherDriver(&'a [String]),
    /// Entry 2: the virtual cables.
    Cables,
    /// No mode (notice E3) — and the APO's, which has no output lane (D9) and never runs in 1.1.0.
    Nothing,
}

impl<'a> OutputKinds<'a> {
    /// What the effective entry lets the output lane stand on: `owned` lists the FxSound endpoints
    /// of the devnode CrossFX owns while it works, `ours` every endpoint of a devnode CrossFX owns
    /// whatever its state (`driver::DriverFacts`).
    pub(crate) const fn of(
        effective: Option<Entry>,
        owned: &'a [String],
        ours: &'a [String],
    ) -> Self {
        match effective {
            Some(Entry::FxsoundCrossfx) => Self::CrossfxDriver(owned),
            Some(Entry::FxsoundOther) => Self::OtherDriver(ours),
            Some(Entry::Cable) => Self::Cables,
            Some(Entry::Apo) | None => Self::Nothing,
        }
    }

    /// Whether the output lane may stand on `endpoint`, a playback endpoint of a virtual device of
    /// `kind`.
    fn allows(self, endpoint: &Endpoint, kind: VirtualKind) -> bool {
        let owned = |ids: &[String]| ids.contains(&endpoint.id);
        match self {
            Self::CrossfxDriver(ids) => kind == VirtualKind::FxSound && owned(ids),
            Self::OtherDriver(ids) => kind == VirtualKind::FxSound && !owned(ids),
            Self::Cables => kind.is_cable(),
            Self::Nothing => false,
        }
    }
}

/// How many cables among `endpoints` the microphone's lane could stand on
/// ([`ModeFacts::microphone_cables`]): playback endpoints into one recording side are one cable.
pub(crate) fn microphone_cables(endpoints: &[Endpoint]) -> u8 {
    let mut twins: Vec<&str> = endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
        .filter_map(|render| capture_twin(render, endpoints))
        .map(|twin| twin.id.as_str())
        .collect();
    twins.sort_unstable();
    twins.dedup();
    u8::try_from(twins.len()).unwrap_or(u8::MAX)
}

/// The sound-mode facts the endpoint list gives (the resolver's inputs,
/// `crossfx_core::audio_mode`): entry 3's devnode working when one of its playback endpoints
/// (`owned`) is listed, entry 4's when another FxSound playback endpoint is, and whether a cable's
/// playback side is. Only what an active endpoint shows: a devnode that is disabled, broken or held
/// by another session, the edition and the install's facts are not in it. For the read-only probe
/// ([`plan_auto`]) and the tests only; the engine resolves on `driver::facts`, and so must anything
/// that reports the mode.
pub(crate) fn lane_facts(endpoints: &[Endpoint], owned: &[String]) -> ModeFacts {
    let renders = || {
        endpoints
            .iter()
            .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
            .filter_map(|endpoint| endpoint.virtual_kind().map(|kind| (kind, endpoint)))
    };
    let fxsound = |crossfx: bool| {
        renders().any(|(kind, endpoint)| {
            kind == VirtualKind::FxSound && owned.contains(&endpoint.id) == crossfx
        })
    };
    let working = |present: bool| present.then_some(DriverState::Working);
    let mut facts = ModeFacts {
        other_driver: working(fxsound(false)),
        cable: renders().any(|(kind, _)| kind.is_cable()),
        microphone_cables: microphone_cables(endpoints),
        ..ModeFacts::default()
    };
    facts.crossfx_driver.devnode = working(fxsound(true));
    facts
}

/// [`plan`] as the engine runs it while the user chose nothing (`auto`) and no FxSound device is
/// CrossFX's own: what 1.0 did — FxSound's driver first, then a cable. For the read-only probe,
/// which shows what the lanes would take as though both were on, and for the tests that look at
/// what the lanes take, not at the sound modes.
pub(crate) fn plan_auto(
    endpoints: &[Endpoint],
    output_enabled: bool,
    input_on: Option<&str>,
    in_use: impl Fn(&str) -> bool,
) -> VirtualPlan {
    let resolution = crossfx_core::audio_mode::resolve(
        &crossfx_core::AudioMode::Auto,
        &lane_facts(endpoints, &[]),
    );
    plan(
        endpoints,
        OutputKinds::of(resolution.effective, &[], &[]),
        output_enabled,
        input_on,
        in_use,
    )
}

/// Choose each lane's virtual device among `endpoints`.
///
/// The output lane takes the best playback endpoint of a virtual device the effective sound mode
/// allows (`kinds`): [`VirtualKind`]'s order, then the adapter's name, so that the choice does not
/// change with the order the endpoints are listed in — nor with the names CrossFX itself gives a
/// cable (`super::cable_names`), which would send a lane to and fro between two of them. Of one
/// cable's two playback endpoints the sixteen-channel one comes last: the other is the one named
/// "CrossFX Output", and what is played into one is not heard by a lane on the other. The input lane takes the best cable with a recording
/// side that is not the output lane's — while the output lane is on: with the speakers' lane off, a
/// machine with one cable can process its microphone through it. The output lane's choice is made
/// whether or not it is on, because it is also the device a default left behind by a killed run is
/// looked for on. The input lane takes cables only, whatever the mode (the driver design §4.12).
///
/// "Not the output lane's" is the cable, not only its playback endpoint: VB-CABLE has two playback
/// endpoints, "CABLE Input" and "CABLE In 16ch", which play into one recording endpoint, "CABLE
/// Output" (the shared-twin guard, the selector design §7.3). With the output lane on one of them
/// the other is no cable of the microphone's own: applications recording from "CABLE Output" would
/// hear the microphone mixed with everything played into the cable. Two playback endpoints whose
/// recording side ([`capture_twin`]) is one endpoint are one cable here.
///
/// The input lane keeps the cable it stands on (`input_on`, its playback endpoint) for as long as
/// that is still one it may have: a cable that sorts first, or that the speakers' lane has just
/// freed, is no reason to move the recording default — and every application recording from it —
/// to another. The output lane keeps no such claim: FxSound's own driver, installed while the
/// lane runs on a cable, is the device the original would stand on, and the lane moves there —
/// when the mode lets it (`auto`, or a driver entry chosen).
///
/// Nor does the input lane take a cable the user has in use (`in_use`, for either side's endpoint:
/// a default of theirs, the device the output lane plays to): it would mix the microphone into
/// what they send through it, and make its recording side the default of whatever records it. It
/// has none then, and the plan says why ([`VirtualPlan::input_in_use`]). A default Windows put on
/// a cable by itself is no use of the user's (`super`, "Whose default it is"): `in_use` leaves it
/// out, and the cable is the lane's to take.
pub(crate) fn plan(
    endpoints: &[Endpoint],
    kinds: OutputKinds<'_>,
    output_enabled: bool,
    input_on: Option<&str>,
    in_use: impl Fn(&str) -> bool,
) -> VirtualPlan {
    let mut renders: Vec<(VirtualKind, &Endpoint)> = endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
        .filter_map(|endpoint| endpoint.virtual_kind().map(|kind| (kind, endpoint)))
        .collect();
    renders.sort_by(|(a_kind, a), (b_kind, b)| {
        a_kind
            .cmp(b_kind)
            .then_with(|| a.adapter_order().cmp(&b.adapter_order()))
            .then_with(|| a.is_16ch().cmp(&b.is_16ch()))
            .then_with(|| a.label().cmp(b.label()))
            .then_with(|| a.id.cmp(&b.id))
    });
    let output = renders
        .iter()
        .find(|&&(kind, endpoint)| kinds.allows(endpoint, kind))
        .map(|&(kind, endpoint)| VirtualDevice {
            kind,
            render: endpoint.id.clone(),
            name: endpoint.label().to_owned(),
            capture: None,
        });
    let taken = output
        .as_ref()
        .filter(|_| output_enabled)
        .map(|device| device.render.clone());
    // The recording side of the cable the output lane is on: another playback endpoint into it is
    // the same cable.
    let taken_twin = taken.as_deref().and_then(|render| {
        endpoints
            .iter()
            .find(|endpoint| endpoint.id == render)
            .and_then(|render| capture_twin(render, endpoints))
            .map(|twin| twin.id.clone())
    });
    let other_cable = |twin: &Endpoint| taken_twin.as_deref() != Some(twin.id.as_str());
    let free = |&&(kind, endpoint): &&(VirtualKind, &Endpoint)| {
        kind.is_cable() && taken.as_deref() != Some(endpoint.id.as_str()) && !in_use(&endpoint.id)
    };
    let kept = renders
        .iter()
        .filter(free)
        .find(|(_, endpoint)| input_on == Some(endpoint.id.as_str()));
    let input = kept
        .into_iter()
        .chain(renders.iter().filter(free))
        .find_map(|&(kind, endpoint)| {
            capture_twin(endpoint, endpoints)
                .filter(|twin| other_cable(twin) && !in_use(&twin.id))
                .map(|twin| VirtualDevice {
                    kind,
                    render: endpoint.id.clone(),
                    name: endpoint.label().to_owned(),
                    capture: Some(twin.id.clone()),
                })
        });
    // With none taken, any cable the output lane leaves and that has a recording side was passed
    // over for being in use.
    let input_in_use = input.is_none()
        && renders.iter().any(|&(kind, endpoint)| {
            kind.is_cable()
                && taken.as_deref() != Some(endpoint.id.as_str())
                && capture_twin(endpoint, endpoints).is_some_and(other_cable)
        });
    VirtualPlan {
        output,
        input,
        input_in_use,
    }
}

/// Whether the output lane's device and the input lane's are one Bluetooth headset — its
/// headphones and its microphone — which Windows switches to the hands-free profile, mono and 8 or
/// 16 kHz, whenever the microphone records: the Windows face of what the Linux engine warns of
/// with [`crate::ONE_HEADSET_ON_BOTH_LANES`]. One headset is one container: every endpoint of a
/// physical device shares its `PKEY_Device_ContainerId`.
pub(crate) fn one_headset(output: &Endpoint, input: &Endpoint) -> bool {
    output.is_bluetooth()
        && input.is_bluetooth()
        && output.container.is_some()
        && output.container == input.container
}

/// What the far end of the microphone lane's echo canceller is chosen from ([`far_end`]): the
/// device the user hears, as far as CrossFX can tell.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FarFacts<'a> {
    /// The user's pick under "Echo reference": an endpoint's ID or its name. `None`: automatic.
    pub(crate) pick: Option<&'a str>,
    /// The playback endpoints on which a process that records from CrossFX's cable holds an
    /// active render session: where the call application plays (any order, repeats allowed).
    pub(crate) calls: &'a [String],
    /// The real device the output lane's rules chose last (`Lane::target`), also while the lane
    /// is held — the power off, or the original FxSound running and rendering to that device.
    pub(crate) output: Option<&'a str>,
    /// The playback default for communications, and for the console.
    pub(crate) communications: Option<&'a str>,
    pub(crate) console: Option<&'a str>,
    /// The last real device the output lane targeted this run, kept when a detach cleared it.
    pub(crate) last_output: Option<&'a str>,
}

/// Which of [`far_end`]'s rules found the far device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FarRule {
    /// The user's pick, "Echo reference".
    Pick,
    /// The device a call application plays to.
    CallApplication,
    /// The output lane's device.
    OutputLane,
    /// The playback default for communications.
    Communications,
    /// The playback default for the console.
    Console,
    /// The last device the output lane played to.
    LastOutput,
}

impl FarRule {
    /// How the status names it ([`crossfx_core::messages::EchoCancelStats::far_end_from`]).
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Pick => "echo reference",
            Self::CallApplication => "call application",
            Self::OutputLane => "output lane",
            Self::Communications => "communications default",
            Self::Console => "default device",
            Self::LastOutput => "last output device",
        }
    }
}

/// What [`far_end`] chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FarChoice {
    /// This playback endpoint, by this rule.
    Device { id: String, rule: FarRule },
    /// None: the microphone runs without cancellation. `ambiguous` when a call application plays
    /// to more than one device and nothing tells which one the user hears — guessed, a wrong
    /// device would be worse than none (AEC3 then passes the echo through anyway).
    Nothing { ambiguous: bool },
}

impl FarChoice {
    /// The endpoint chosen, if any.
    pub(crate) fn id(&self) -> Option<&str> {
        match self {
            Self::Device { id, .. } => Some(id),
            Self::Nothing { .. } => None,
        }
    }
}

/// The far end of the microphone lane's echo canceller: the real playback endpoint whose loopback
/// carries what the user hears (integration design §2.1, with our check of Qwen's Q3 report).
///
/// Never a virtual endpoint — FxSound's driver, a cable's playback side: what is played into one
/// is heard only after whatever renders it to a real device. Every rule takes only an active,
/// real playback endpoint of `endpoints`; one that is not is passed over, as if not named. In
/// order:
///
/// 1. the user's pick, by ID, or else by name;
/// 2. the device a call application plays to: the one endpoint of `calls`, or, when it plays to
///    several, the output lane's device among them, else the communications default among them,
///    else none at all ([`FarChoice::Nothing`] with `ambiguous`) — no other session's category
///    can be read, so nothing else would tell them apart;
/// 3. the output lane's device, also while the lane is held;
/// 4. the playback default for communications, then for the console;
/// 5. the last device the output lane played to;
/// 6. none.
///
/// A function of its arguments alone, so that the same facts always give the same device.
pub(crate) fn far_end(endpoints: &[Endpoint], facts: &FarFacts<'_>) -> FarChoice {
    let real = |id: &str| {
        endpoints.iter().find(|endpoint| {
            endpoint.direction == DeviceDirection::Output
                && endpoint.virtual_kind().is_none()
                && endpoint.id == id
        })
    };
    let device = |id: &str, rule| FarChoice::Device {
        id: id.to_owned(),
        rule,
    };
    if let Some(pick) = facts.pick.filter(|pick| !pick.is_empty()) {
        let by_name = || {
            endpoints.iter().find(|endpoint| {
                endpoint.direction == DeviceDirection::Output
                    && endpoint.virtual_kind().is_none()
                    && (endpoint.friendly_name == pick || endpoint.label() == pick)
            })
        };
        if let Some(endpoint) = real(pick).or_else(by_name) {
            return device(&endpoint.id, FarRule::Pick);
        }
    }
    let mut calls: Vec<&str> = facts
        .calls
        .iter()
        .map(String::as_str)
        .filter(|id| real(id).is_some())
        .collect();
    calls.sort_unstable();
    calls.dedup();
    match calls.as_slice() {
        [] => {}
        [one] => return device(one, FarRule::CallApplication),
        several => {
            let among = |id: &&str| several.contains(id);
            return facts
                .output
                .filter(among)
                .or_else(|| facts.communications.filter(among))
                .map_or(FarChoice::Nothing { ambiguous: true }, |id| {
                    device(id, FarRule::CallApplication)
                });
        }
    }
    for (id, rule) in [
        (facts.output, FarRule::OutputLane),
        (facts.communications, FarRule::Communications),
        (facts.console, FarRule::Console),
        (facts.last_output, FarRule::LastOutput),
    ] {
        if let Some(id) = id.filter(|id| real(id).is_some()) {
            return device(id, rule);
        }
    }
    FarChoice::Nothing { ambiguous: false }
}

impl crate::InstalledCables {
    /// What `endpoints` hold, as [`Endpoint::virtual_kind`] tells it from the adapter's name: a
    /// cable on either side of one ([`VirtualKind::is_cable`]), and every playback endpoint with
    /// whether it is a virtual device at all.
    pub(crate) fn among(endpoints: &[Endpoint]) -> Self {
        Self {
            cable: endpoints
                .iter()
                .any(|endpoint| endpoint.virtual_kind().is_some_and(VirtualKind::is_cable)),
            playback: endpoints
                .iter()
                .filter(|endpoint| endpoint.direction == DeviceDirection::Output)
                .map(|endpoint| {
                    (
                        endpoint.label().to_owned(),
                        endpoint.virtual_kind().is_some(),
                    )
                })
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An endpoint written out the way this machine's property stores describe them.
    pub(crate) fn endpoint(
        id: &str,
        direction: DeviceDirection,
        friendly: &str,
        description: &str,
        adapter: &str,
    ) -> Endpoint {
        Endpoint {
            id: id.to_owned(),
            direction,
            friendly_name: friendly.to_owned(),
            description: description.to_owned(),
            interface_name: adapter.to_owned(),
            adapter_was: None,
            enumerator: "HDAUDIO".to_owned(),
            container: None,
            form_factor: Some(match direction {
                DeviceDirection::Output => 1,
                DeviceDirection::Input => 4,
            }),
            jack_subtype: String::new(),
            parent: None,
        }
    }

    /// An endpoint of a driver with no hardware, which the system enumerates (`ROOT`), as
    /// FxSound's driver and the virtual cables are.
    pub(crate) fn virtual_endpoint(
        id: &str,
        direction: DeviceDirection,
        friendly: &str,
        description: &str,
        adapter: &str,
    ) -> Endpoint {
        Endpoint {
            enumerator: "ROOT".to_owned(),
            ..endpoint(id, direction, friendly, description, adapter)
        }
    }

    pub(crate) const OUT: DeviceDirection = DeviceDirection::Output;
    pub(crate) const IN: DeviceDirection = DeviceDirection::Input;

    /// Whether `endpoint` is offered while no lane stands on anything: only FxSound's driver is
    /// CrossFX's then.
    fn offered_alone(endpoint: &Endpoint) -> bool {
        is_offered(
            endpoint,
            &crossfx_endpoints(std::slice::from_ref(endpoint), &[]),
        )
    }

    pub(crate) fn speakers() -> Endpoint {
        endpoint(
            "{0.0.0.00000000}.{037f540c}",
            OUT,
            "Динамики (Realtek(R) Audio)",
            "Динамики",
            "Realtek(R) Audio",
        )
    }

    pub(crate) fn fxsound() -> Endpoint {
        virtual_endpoint(
            "{0.0.0.00000000}.{73ca9fe5}",
            OUT,
            "FxSound Speakers (FxSound Audio Enhancer)",
            "FxSound Speakers",
            "FxSound Audio Enhancer",
        )
    }

    pub(crate) fn microphone() -> Endpoint {
        endpoint(
            "{0.0.1.00000000}.{c280c4f6}",
            IN,
            "Набор микрофонов (Realtek(R) Audio)",
            "Набор микрофонов",
            "Realtek(R) Audio",
        )
    }

    /// What programs record from VoiceMeeter.
    pub(crate) fn mixer_output() -> Endpoint {
        virtual_endpoint(
            "{0.0.1.00000000}.{voicemeeter-out}",
            IN,
            "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
            "VoiceMeeter Output",
            "VB-Audio VoiceMeeter VAIO",
        )
    }

    /// A microphone some program makes, which CrossFX knows nothing of.
    pub(crate) fn software_microphone() -> Endpoint {
        virtual_endpoint(
            "{0.0.1.00000000}.{phone-microphone}",
            IN,
            "Microphone (Phone Microphone)",
            "Microphone",
            "Phone Microphone",
        )
    }

    pub(crate) fn cable() -> [Endpoint; 2] {
        [
            virtual_endpoint(
                "{0.0.0.00000000}.{cable-in}",
                OUT,
                "CABLE Input (VB-Audio Virtual Cable)",
                "CABLE Input",
                "VB-Audio Virtual Cable",
            ),
            virtual_endpoint(
                "{0.0.1.00000000}.{cable-out}",
                IN,
                "CABLE Output (VB-Audio Virtual Cable)",
                "CABLE Output",
                "VB-Audio Virtual Cable",
            ),
        ]
    }

    /// A second VB-Cable, installed beside the first: Windows numbers its adapter.
    pub(crate) fn cable_2() -> [Endpoint; 2] {
        [
            virtual_endpoint(
                "{0.0.0.00000000}.{cable2-in}",
                OUT,
                "CABLE Input (2- VB-Audio Virtual Cable)",
                "CABLE Input",
                "2- VB-Audio Virtual Cable",
            ),
            virtual_endpoint(
                "{0.0.1.00000000}.{cable2-out}",
                IN,
                "CABLE Output (2- VB-Audio Virtual Cable)",
                "CABLE Output",
                "2- VB-Audio Virtual Cable",
            ),
        ]
    }

    /// VB-CABLE's second playback endpoint, "CABLE In 16ch", which plays into the same recording
    /// endpoint as "CABLE Input" ([`cable`]'s "CABLE Output"): one cable with two ways in.
    pub(crate) fn cable_16ch() -> Endpoint {
        virtual_endpoint(
            "{0.0.0.00000000}.{cable-in-16ch}",
            OUT,
            "CABLE In 16ch (VB-Audio Virtual Cable)",
            "CABLE In 16ch",
            "VB-Audio Virtual Cable",
        )
    }

    pub(crate) fn cable_a() -> [Endpoint; 2] {
        [
            virtual_endpoint(
                "{0.0.0.00000000}.{cable-a-in}",
                OUT,
                "CABLE-A Input (VB-Audio Cable A)",
                "CABLE-A Input",
                "VB-Audio Cable A",
            ),
            virtual_endpoint(
                "{0.0.1.00000000}.{cable-a-out}",
                IN,
                "CABLE-A Output (VB-Audio Cable A)",
                "CABLE-A Output",
                "VB-Audio Cable A",
            ),
        ]
    }

    #[test]
    fn fxsound_s_driver_is_found_by_its_name_whatever_windows_puts_in_front_of_it() {
        assert_eq!(fxsound().virtual_kind(), Some(VirtualKind::FxSound));
        let second = Endpoint {
            friendly_name: "FxSound Speakers (2- FxSound Audio Enhancer)".to_owned(),
            interface_name: String::new(),
            ..fxsound()
        };
        assert_eq!(second.virtual_kind(), Some(VirtualKind::FxSound));
        let legacy = Endpoint {
            friendly_name: "Speakers (DFX Audio Enhancer)".to_owned(),
            interface_name: "DFX Audio Enhancer".to_owned(),
            ..fxsound()
        };
        assert_eq!(legacy.virtual_kind(), Some(VirtualKind::FxSound));
        // Its recording endpoints are the driver's too, and so never a microphone to pick.
        let aux = virtual_endpoint(
            "{0.0.1.00000000}.{dc173c80}",
            IN,
            "Внутренний разъем  AUX (FxSound Audio Enhancer)",
            "Внутренний разъем  AUX",
            "FxSound Audio Enhancer",
        );
        assert_eq!(aux.virtual_kind(), Some(VirtualKind::FxSound));
        assert!(!offered_alone(&aux));
        assert!(!offered_alone(&fxsound()));
        assert!(offered_alone(&speakers()));
        assert!(offered_alone(&microphone()));
    }

    #[test]
    fn a_cable_is_told_by_the_name_the_settings_keep() {
        for endpoint in cable().iter().chain(&cable_2()).chain(&cable_a()) {
            assert!(is_cable_name(&endpoint.friendly_name), "{endpoint:?}");
        }
        for name in [microphone().friendly_name.as_str(), "", "CABLE Output"] {
            assert!(!is_cable_name(name), "{name}");
        }
    }

    #[test]
    fn cables_are_found_by_their_adapter_and_nothing_else_is() {
        let [input, output] = cable();
        assert_eq!(input.virtual_kind(), Some(VirtualKind::VbCable));
        assert_eq!(output.virtual_kind(), Some(VirtualKind::VbCable));
        let [a, _] = cable_a();
        assert_eq!(a.virtual_kind(), Some(VirtualKind::VbAudioCable));
        let hifi = virtual_endpoint(
            "hifi",
            OUT,
            "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)",
            "Hi-Fi Cable Input",
            "VB-Audio Hi-Fi Cable",
        );
        assert_eq!(hifi.virtual_kind(), Some(VirtualKind::VbAudioCable));
        let line = virtual_endpoint(
            "line1",
            OUT,
            "Line 1 (Virtual Audio Cable)",
            "Line 1",
            "Virtual Audio Cable",
        );
        assert_eq!(line.virtual_kind(), Some(VirtualKind::VirtualAudioCable));
        // An adapter that says nothing: the name in brackets decides.
        let unnamed = Endpoint {
            interface_name: String::new(),
            ..cable()[0].clone()
        };
        assert_eq!(unnamed.virtual_kind(), Some(VirtualKind::VbCable));
        // VoiceMeeter is a mixer that plays what it is given to the speakers itself: as the
        // device CrossFX captures, it would play everything twice. Nor is a streaming device
        // a cable.
        for (friendly, adapter) in [
            (
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                "VB-Audio VoiceMeeter VAIO",
            ),
            (
                "Speakers (Steam Streaming Speakers)",
                "Steam Streaming Speakers",
            ),
            ("Динамики (Realtek(R) Audio)", "Realtek(R) Audio"),
            // A device numbered by Windows is still only what its name says.
            ("Динамики (2- Realtek(R) Audio)", "2- Realtek(R) Audio"),
        ] {
            let other = virtual_endpoint("x", OUT, friendly, "", adapter);
            assert_eq!(other.virtual_kind(), None, "{friendly}");
            assert!(offered_alone(&other));
        }
    }

    #[test]
    fn only_a_real_microphone_and_one_unknown_may_have_the_effect() {
        for endpoint in [microphone(), software_microphone()] {
            assert!(!endpoint.is_mixer_output() && endpoint.may_have_the_effect());
        }
        let [cable_in, cable_out] = cable();
        for endpoint in [cable_in, cable_out, speakers()] {
            assert!(!endpoint.is_mixer_output() && !endpoint.may_have_the_effect());
        }
        for (friendly, adapter) in [
            (
                "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
                "VB-Audio VoiceMeeter VAIO",
            ),
            (
                "Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)",
                "VB-Audio Voicemeeter VAIO",
            ),
            (
                "VoiceMeeter Aux Output (2- VB-Audio VoiceMeeter AUX VAIO)",
                "2- VB-Audio VoiceMeeter AUX VAIO",
            ),
            ("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)", ""),
        ] {
            let mixer = virtual_endpoint("x", IN, friendly, "", adapter);
            assert!(mixer.is_mixer_output(), "{friendly}");
            assert!(!mixer.may_have_the_effect(), "{friendly}");
            // For a lane through a cable it stays a device like any other.
            assert_eq!(mixer.virtual_kind(), None, "{friendly}");
            // A device on a hardware bus may call itself anything.
            let device = Endpoint {
                enumerator: "USB".to_owned(),
                ..mixer.clone()
            };
            assert!(device.may_have_the_effect(), "{friendly}");
            let playback = Endpoint {
                direction: OUT,
                ..mixer
            };
            assert!(!playback.is_mixer_output(), "{friendly}");
        }
    }

    #[test]
    fn a_cable_windows_numbered_as_a_second_instance_is_a_cable_too() {
        for (adapter, kind) in [
            ("2- VB-Audio Virtual Cable", VirtualKind::VbCable),
            ("3- VB-Audio Cable A", VirtualKind::VbAudioCable),
            ("2- VB-Audio Hi-Fi Cable", VirtualKind::VbAudioCable),
            ("2- Virtual Audio Cable", VirtualKind::VirtualAudioCable),
            ("12- Virtual Audio Cable", VirtualKind::VirtualAudioCable),
        ] {
            let numbered = virtual_endpoint(
                "numbered",
                OUT,
                &format!("Line 1 ({adapter})"),
                "Line 1",
                adapter,
            );
            assert_eq!(numbered.virtual_kind(), Some(kind), "{adapter}");
            // A device for the speakers' lane, and then CrossFX's.
            let device = plan_auto(std::slice::from_ref(&numbered), true, None, |_| false)
                .output
                .unwrap_or_else(|| panic!("{adapter}: a device for the speakers"));
            let ours = crossfx_endpoints(std::slice::from_ref(&numbered), &[&device]);
            assert!(!is_offered(&numbered, &ours), "{adapter}");
        }
        // An adapter that says nothing: the name in brackets, number and all.
        let unnamed = virtual_endpoint(
            "unnamed",
            OUT,
            "CABLE Input (2- VB-Audio Virtual Cable)",
            "CABLE Input",
            "",
        );
        assert_eq!(unnamed.virtual_kind(), Some(VirtualKind::VbCable));
        // A number with no dash after it is part of the name, not Windows' count.
        let other = virtual_endpoint("x", OUT, "x", "", "2 VB-Audio Virtual Cable");
        assert_eq!(other.virtual_kind(), None);
        assert_eq!(without_instance_number("2- name"), "name");
        assert_eq!(without_instance_number("name"), "name");
        assert_eq!(without_instance_number("2-name"), "2-name");
    }

    #[test]
    fn two_vb_cables_side_by_side_are_two_cables_each_with_its_own_recording_side() {
        let [c_in, c_out] = cable();
        let [c2_in, c2_out] = cable_2();
        let all = [
            speakers(),
            microphone(),
            c_in.clone(),
            c_out.clone(),
            c2_in.clone(),
            c2_out.clone(),
        ];
        for endpoint in &all[2..] {
            assert_eq!(endpoint.virtual_kind(), Some(VirtualKind::VbCable));
        }
        assert_eq!(capture_twin(&c_in, &all).map(|e| &e.id), Some(&c_out.id));
        assert_eq!(capture_twin(&c2_in, &all).map(|e| &e.id), Some(&c2_out.id));
        // One for each lane.
        let plan = plan_auto(&all, true, None, |_| false);
        let output = plan.output.expect("a cable for the speakers");
        let input = plan.input.expect("another for the microphone");
        assert_ne!(output.render, input.render);
        let twin = |render: &str| {
            all.iter()
                .find(|endpoint| endpoint.id == render)
                .and_then(|endpoint| capture_twin(endpoint, &all))
                .map(|endpoint| endpoint.id.clone())
        };
        assert_eq!(input.capture, twin(&input.render));
    }

    #[test]
    fn a_device_on_a_hardware_bus_is_never_virtual_whatever_it_calls_itself() {
        // A USB gadget whose product string is FxSound's driver's name, or a cable's; a Bluetooth
        // device advertising one.
        for (bus, friendly, adapter) in [
            (
                "USB",
                "Speakers (FxSound Audio Enhancer)",
                "FxSound Audio Enhancer",
            ),
            (
                "USB",
                "Speakers (VB-Audio Virtual Cable)",
                "VB-Audio Virtual Cable",
            ),
            (
                "BTHENUM",
                "Headphones (VB-Audio Virtual Cable)",
                "VB-Audio Virtual Cable",
            ),
            (
                "BTHHFENUM",
                "Headset (Virtual Audio Cable)",
                "Virtual Audio Cable",
            ),
            (
                "HDAUDIO",
                "Speakers (DFX Audio Enhancer)",
                "DFX Audio Enhancer",
            ),
        ] {
            let spoof = Endpoint {
                enumerator: bus.to_owned(),
                ..virtual_endpoint("spoof", OUT, friendly, "Speakers", adapter)
            };
            assert!(spoof.on_hardware_bus(), "{bus}");
            assert_eq!(spoof.virtual_kind(), None, "{bus} {friendly}");
            assert!(offered_alone(&spoof), "{bus} {friendly}");
            // Nothing for a lane to stand on.
            assert_eq!(
                plan_auto(&[speakers(), spoof.clone()], true, None, |_| false),
                VirtualPlan::default(),
                "{bus} {friendly}"
            );
        }
        // The system's own enumerators, and a store that names none, decide nothing.
        for bus in ["ROOT", "SWD", ""] {
            let device = Endpoint {
                enumerator: bus.to_owned(),
                ..fxsound()
            };
            assert!(!device.on_hardware_bus(), "{bus:?}");
            assert_eq!(device.virtual_kind(), Some(VirtualKind::FxSound), "{bus:?}");
        }
    }

    #[test]
    fn the_output_lane_prefers_fxsound_s_driver_and_the_input_lane_takes_a_cable_of_its_own() {
        let [cable_in, cable_out] = cable();
        let all = [
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ];
        let plan = plan_auto(&all, true, None, |_| false);
        let output = plan.output.expect("FxSound's driver");
        assert_eq!(output.kind, VirtualKind::FxSound);
        assert_eq!(output.render, fxsound().id);
        assert_eq!(output.capture, None);
        assert_eq!(output.default_endpoint(OUT), Some(fxsound().id.as_str()));
        let input = plan.input.expect("the cable");
        assert_eq!(input.render, cable_in.id);
        assert_eq!(input.capture.as_deref(), Some(cable_out.id.as_str()));
        assert_eq!(input.default_endpoint(IN), Some(cable_out.id.as_str()));
    }

    #[test]
    fn one_cable_serves_the_output_lane_and_leaves_the_microphone_without_one() {
        let [cable_in, cable_out] = cable();
        let all = [speakers(), microphone(), cable_in.clone(), cable_out];
        let plan_on = plan_auto(&all, true, None, |_| false);
        assert_eq!(
            plan_on.output.as_ref().map(|d| d.render.as_str()),
            Some(cable_in.id.as_str())
        );
        assert_eq!(plan_on.input, None, "the only cable is the speakers'");
        // With the speakers' lane off, the microphone may have it.
        let plan_off = plan_auto(&all, false, None, |_| false);
        assert_eq!(
            plan_off.input.as_ref().map(|d| d.render.as_str()),
            Some(cable_in.id.as_str())
        );
        // A second cable is the microphone's whatever the speakers do.
        let [a_in, a_out] = cable_a();
        let more = [
            speakers(),
            cable()[0].clone(),
            cable()[1].clone(),
            a_in.clone(),
            a_out,
        ];
        let plan = plan_auto(&more, true, None, |_| false);
        assert_eq!(plan.output.map(|d| d.kind), Some(VirtualKind::VbCable));
        assert_eq!(plan.input.map(|d| d.render), Some(a_in.id));
    }

    #[test]
    fn the_microphone_keeps_its_cable_while_it_may_and_the_speakers_keep_their_preference() {
        let [c_in, c_out] = cable();
        let [a_in, a_out] = cable_a();
        let all = [speakers(), c_in.clone(), c_out, a_in.clone(), a_out];
        // The speakers take VB-Cable, the microphone Cable A.
        let on = plan_auto(&all, true, None, |_| false);
        assert_eq!(
            on.output.as_ref().map(|d| d.render.as_str()),
            Some(c_in.id.as_str())
        );
        assert_eq!(
            on.input.as_ref().map(|d| d.render.as_str()),
            Some(a_in.id.as_str())
        );
        // The speakers' lane is switched off and VB-Cable is free, and sorts first: the
        // microphone stays where it is.
        let off = plan_auto(&all, false, Some(&a_in.id), |_| false);
        assert_eq!(off.input.map(|d| d.render), Some(a_in.id.clone()));
        // Nothing kept, it would have taken VB-Cable.
        let fresh = plan_auto(&all, false, None, |_| false);
        assert_eq!(fresh.input.map(|d| d.render), Some(c_in.id.clone()));
        // A cable the speakers' lane takes back is not kept for the microphone.
        let taken = plan_auto(&all, true, Some(&c_in.id), |_| false);
        assert_eq!(taken.input.map(|d| d.render), Some(a_in.id.clone()));
        // Nor is one that has gone, or that is no cable at all.
        let gone = plan_auto(&all[..3], false, Some(&a_in.id), |_| false);
        assert_eq!(gone.input.map(|d| d.render), Some(c_in.id.clone()));
        let fx = [fxsound(), speakers()];
        assert_eq!(
            plan_auto(&fx, false, Some(&fxsound().id), |_| false).input,
            None
        );
    }

    #[test]
    fn a_cable_no_lane_stands_on_is_a_device_like_any_other_and_one_a_lane_stands_on_is_crossfx_s()
    {
        let [c_in, c_out] = cable();
        let all = [
            speakers(),
            fxsound(),
            microphone(),
            c_in.clone(),
            c_out.clone(),
        ];
        // The speakers' lane on FxSound's driver, the microphone's on nothing: the cable is a
        // device the user may pick, as the original would have it.
        let plan = plan_auto(&all, true, None, |_| false);
        let output = plan.output.clone().expect("FxSound's driver");
        let ours = crossfx_endpoints(&all, &[&output]);
        assert_eq!(ours, [fxsound().id]);
        for endpoint in [&c_in, &c_out, &speakers(), &microphone()] {
            assert!(is_offered(endpoint, &ours), "{}", endpoint.label());
        }
        assert!(!is_offered(&fxsound(), &ours));
        // The microphone's lane on it: both of its sides are CrossFX's.
        let input = plan.input.expect("the cable");
        let ours = crossfx_endpoints(&all, &[&output, &input]);
        assert!(!is_offered(&c_in, &ours) && !is_offered(&c_out, &ours));
        assert!(is_offered(&speakers(), &ours));
        // The speakers' lane's cable, its recording side included, which nothing of CrossFX's
        // records: offered as a microphone, it would hand the speakers' sound to a recorder.
        let only = [speakers(), microphone(), c_in.clone(), c_out.clone()];
        let output = plan_of(&only).output.expect("the cable");
        assert_eq!(output.capture, None);
        let ours = crossfx_endpoints(&only, &[&output]);
        assert!(!is_offered(&c_in, &ours) && !is_offered(&c_out, &ours));
        // Either side of a cable names the whole cable.
        assert_eq!(
            device_of(&c_out.id, &all),
            [c_out.id.clone(), c_in.id.clone()]
        );
        assert_eq!(
            device_of(&c_in.id, &all),
            [c_in.id.clone(), c_out.id.clone()]
        );
        assert_eq!(device_of(&speakers().id, &all), [speakers().id]);
        assert_eq!(device_of("gone", &all), ["gone"]);
    }

    /// The plan with the speakers' lane on, nothing kept and nothing in the user's use.
    fn plan_of(endpoints: &[Endpoint]) -> VirtualPlan {
        plan_auto(endpoints, true, None, |_| false)
    }

    #[test]
    fn the_microphone_never_takes_a_cable_the_user_has_in_use() {
        let [c_in, c_out] = cable();
        let [a_in, a_out] = cable_a();
        let all = [
            speakers(),
            fxsound(),
            microphone(),
            c_in.clone(),
            c_out.clone(),
            a_in.clone(),
            a_out,
        ];
        assert_eq!(
            plan_of(&all).input.map(|d| d.render),
            Some(c_in.id.clone()),
            "VB-Cable first, when nobody uses it"
        );
        // "CABLE Input" the user's playback default, or what the speakers' lane plays to; "CABLE
        // Output" their recording default: Cable A is the microphone's.
        for used in [&c_in.id, &c_out.id] {
            let plan = plan_auto(&all, true, None, |id| id == used.as_str());
            assert_eq!(
                plan.input.map(|d| d.render),
                Some(a_in.id.clone()),
                "{used}"
            );
        }
        // With no other cable the microphone has none, rather than the user's — not even the one it
        // stood on, once the user puts it to use — and the plan says it is in use, not missing.
        let one = [
            speakers(),
            fxsound(),
            microphone(),
            c_in.clone(),
            c_out.clone(),
        ];
        let used = plan_auto(&one, true, None, |id| id == c_in.id);
        assert_eq!(used.input, None);
        assert!(used.input_in_use);
        let used = plan_auto(&one, true, Some(&c_in.id), |id| id == c_out.id);
        assert_eq!(used.input, None);
        assert!(used.input_in_use);
        assert!(!plan_of(&one).input_in_use, "free, and the microphone's");
        // A machine with no cable, or whose only cable is the speakers' lane's, has none for the
        // microphone whatever the user uses.
        assert!(!plan_auto(&one[..3], true, None, |_| true).input_in_use);
        let only_the_speakers = plan_auto(&one[2..], true, None, |_| true);
        assert_eq!(only_the_speakers.input, None);
        assert!(!only_the_speakers.input_in_use);
        // The speakers' lane is held to nothing of the sort: FxSound's driver first, and with none,
        // the cable — a role the user put there is theirs, and stays; one Windows put there by
        // itself the lane adopts, and gives back to a real device (`super::defaults`).
        assert_eq!(
            plan_auto(&one, true, None, |_| true).output.map(|d| d.kind),
            Some(VirtualKind::FxSound)
        );
        assert_eq!(
            plan_auto(&one[2..], true, None, |_| true)
                .output
                .map(|d| d.kind),
            Some(VirtualKind::VbCable)
        );
    }

    #[test]
    fn no_virtual_device_is_no_plan_and_a_cable_without_its_recording_side_is_no_microphone_cable()
    {
        assert_eq!(
            plan_auto(&[speakers(), microphone()], true, None, |_| false),
            VirtualPlan::default()
        );
        let [cable_in, _] = cable();
        let plan = plan_auto(&[fxsound(), cable_in], true, None, |_| false);
        assert!(plan.output.is_some());
        assert_eq!(plan.input, None, "CABLE Output is disabled");
    }

    #[test]
    fn a_virtual_audio_cable_line_is_twinned_with_the_line_of_its_own_name() {
        let line = |n: u8, direction| {
            virtual_endpoint(
                &format!("line{n}-{direction:?}"),
                direction,
                &format!("Line {n} (Virtual Audio Cable)"),
                &format!("Line {n}"),
                "Virtual Audio Cable",
            )
        };
        let all = [line(1, OUT), line(2, OUT), line(1, IN), line(2, IN)];
        assert_eq!(
            capture_twin(&all[1], &all).map(|e| e.id.as_str()),
            Some("line2-Input")
        );
        assert_eq!(
            capture_twin(&all[0], &all).map(|e| e.id.as_str()),
            Some("line1-Input")
        );
        assert_eq!(capture_twin(&fxsound(), &all), None);
        assert_eq!(capture_twin(&speakers(), &all), None);
    }

    #[test]
    fn the_choice_does_not_depend_on_the_order_the_endpoints_come_in() {
        let [a_in, a_out] = cable_a();
        let [c_in, c_out] = cable();
        let forward = [a_in.clone(), a_out.clone(), c_in.clone(), c_out.clone()];
        let backward = [c_out, c_in, a_out, a_in];
        assert_eq!(
            plan_auto(&forward, true, None, |_| false),
            plan_auto(&backward, true, None, |_| false)
        );
        assert_eq!(
            plan_auto(&forward, true, None, |_| false)
                .output
                .map(|d| d.kind),
            Some(VirtualKind::VbCable),
            "VB-Cable before Cable A"
        );
    }

    #[test]
    fn an_endpoint_reaches_the_gui_and_the_rules_under_its_id_and_its_friendly_name() {
        let device = speakers().to_audio_device(3, Some(&speakers().id));
        assert_eq!(device.id, 3);
        assert_eq!(device.name, speakers().id);
        assert_eq!(device.description, "Динамики (Realtek(R) Audio)");
        assert!(device.is_default);
        assert_eq!(device.direction, OUT);
        assert_eq!(device.form_factor, "speaker");
        assert!(!microphone().to_audio_device(4, None).is_default);
        assert_eq!(
            microphone().to_audio_device(4, None).form_factor,
            "microphone"
        );

        let info = speakers().to_device_info(3);
        assert_eq!(info.name, speakers().id);
        assert_eq!(info.description, "Динамики (Realtek(R) Audio)");
        assert_eq!(info.nick, "Динамики");
        assert!(info.available);
        assert_eq!(info.direction, OUT);
        // A store that names nothing still names the device by its ID.
        let bare = Endpoint {
            friendly_name: String::new(),
            description: String::new(),
            ..speakers()
        };
        assert_eq!(bare.label(), bare.id);
        assert_eq!(bare.to_device_info(1).nick, bare.id);
    }

    #[test]
    fn only_an_array_on_the_sound_card_s_own_bus_is_the_computer_s_microphone() {
        // As this machine's stores have them: the lid's array, the jack, a USB microphone.
        let with = |jack: &str, bus: &str, direction| Endpoint {
            jack_subtype: jack.to_owned(),
            enumerator: bus.to_owned(),
            direction,
            ..microphone()
        };
        let (array, plain) = (
            "{DFF21BE5-F70F-11D0-B917-00A0C9223196}",
            "{DFF21BE1-F70F-11D0-B917-00A0C9223196}",
        );
        assert!(with(array, "HDAUDIO", IN).is_built_in_array());
        assert!(with(&array.to_lowercase(), "INTELAUDIO", IN).is_built_in_array());
        assert!(!with(plain, "HDAUDIO", IN).is_built_in_array());
        assert!(!with(plain, "USB", IN).is_built_in_array());
        assert!(!with(array, "USB", IN).is_built_in_array(), "a webcam");
        assert!(!with("", "HDAUDIO", IN).is_built_in_array());
        assert!(!with(array, "HDAUDIO", OUT).is_built_in_array());
    }

    #[test]
    fn localized_names_never_turn_a_usb_or_bluetooth_microphone_into_the_computers_own_array() {
        // A Bluetooth headset (WH-1000XM4) with a localized friendly name: Bluetooth is read from
        // the enumerator, never from words in a localized description, and it is not a built-in
        // array whatever its name says.
        let bt = Endpoint {
            enumerator: "BTHENUM".to_owned(),
            jack_subtype: "{DFF21BE5-F70F-11D0-B917-00A0C9223196}".to_owned(),
            friendly_name: "Микрофон (WH-1000XM4)".to_owned(),
            description: "WH-1000XM4".to_owned(),
            ..microphone()
        };
        assert!(bt.is_bluetooth());
        assert!(!bt.is_built_in_array());
        // An Intel Smart Sound array on Intel's DSP bus with a localized description is built-in
        // from its jack subtype and bus, not from the name.
        let intel = Endpoint {
            enumerator: "INTELAUDIO".to_owned(),
            jack_subtype: "{DFF21BE5-F70F-11D0-B917-00A0C9223196}".to_owned(),
            friendly_name: "Набор микрофонов (Intel Smart Sound)".to_owned(),
            description: "Intel Smart Sound".to_owned(),
            ..microphone()
        };
        assert!(intel.is_built_in_array());
        // A USB webcam array with the same localized-looking description is not built-in.
        let usb = Endpoint {
            enumerator: "USB".to_owned(),
            jack_subtype: "{DFF21BE5-F70F-11D0-B917-00A0C9223196}".to_owned(),
            friendly_name: "Микрофон (USB-камера)".to_owned(),
            ..microphone()
        };
        assert!(!usb.is_built_in_array());
    }

    #[test]
    fn every_endpoint_form_factor_has_its_own_picture() {
        let with = |form, direction| Endpoint {
            form_factor: form,
            direction,
            ..speakers()
        };
        let keys: Vec<&str> = (0..=10)
            .map(|form| with(Some(form), OUT).form_factor().key())
            .collect();
        assert_eq!(
            keys,
            [
                "network",
                "speaker",
                "line-level",
                "headphone",
                "microphone",
                "headset",
                "handset",
                "digital-passthrough",
                "spdif",
                "hdmi",
                "unknown"
            ]
        );
        assert_eq!(with(None, OUT).form_factor(), FormFactor::Unknown);
        // An input that says speakers, or nothing, is a microphone.
        assert_eq!(with(Some(1), IN).form_factor(), FormFactor::Microphone);
        assert_eq!(with(None, IN).form_factor(), FormFactor::Microphone);
        assert_eq!(with(Some(5), IN).form_factor(), FormFactor::Headset);
    }

    #[test]
    fn one_bluetooth_headset_on_both_lanes_is_one_container_on_the_bluetooth_enumerators() {
        let headphones = Endpoint {
            enumerator: "BTHENUM".to_owned(),
            container: Some("{a0b1}".to_owned()),
            form_factor: Some(3),
            ..speakers()
        };
        let hands_free = Endpoint {
            enumerator: "BTHHFENUM".to_owned(),
            container: Some("{a0b1}".to_owned()),
            form_factor: Some(5),
            ..microphone()
        };
        assert!(one_headset(&headphones, &hands_free));
        let other = Endpoint {
            container: Some("{c2d3}".to_owned()),
            ..hands_free.clone()
        };
        assert!(!one_headset(&headphones, &other));
        // A USB headset switches no profile: its microphone leaves its music alone.
        let usb = Endpoint {
            enumerator: "USB".to_owned(),
            ..headphones.clone()
        };
        assert!(!one_headset(&usb, &hands_free));
        // Two endpoints that say no container are not one.
        let unknown = Endpoint {
            container: None,
            ..headphones
        };
        assert!(!one_headset(
            &unknown,
            &Endpoint {
                container: None,
                ..hands_free
            }
        ));
    }

    #[test]
    fn the_microphones_cables_are_those_with_a_recording_side_each_counted_once() {
        let [playback, recording] = cable();
        assert_eq!(microphone_cables(&[]), 0);
        assert_eq!(microphone_cables(&[speakers(), microphone(), fxsound()]), 0);
        assert_eq!(
            microphone_cables(std::slice::from_ref(&playback)),
            0,
            "its recording side is disabled"
        );
        // VB-CABLE's two playback endpoints are one cable.
        let mut all = vec![playback, cable_16ch(), recording];
        assert_eq!(microphone_cables(&all), 1);
        all.extend(cable_a());
        assert_eq!(microphone_cables(&all), 2);
    }

    #[test]
    fn any_cable_is_found_on_either_side_and_the_fxsound_driver_is_no_cable() {
        let found = |endpoints: &[Endpoint]| crate::InstalledCables::among(endpoints).cable;
        assert!(!found(&[]));
        assert!(
            !found(&[speakers(), microphone(), fxsound()]),
            "the original's driver has no recording side for the microphone lane"
        );
        assert!(found(&[speakers(), virtual_audio_cable()]));
        let [playback, recording] = cable();
        assert!(found(&[speakers(), playback]));
        assert!(found(&[microphone(), recording]));
        assert!(found(&cable_a()));
        assert!(found(&cable_2()));
    }

    #[test]
    fn every_playback_endpoint_is_listed_with_whether_the_output_lane_can_stand_on_it() {
        let [playback, recording] = cable();
        let cables = crate::InstalledCables::among(&[
            speakers(),
            microphone(),
            fxsound(),
            virtual_audio_cable(),
            playback,
            recording,
        ]);
        let virtual_ones: Vec<bool> = cables.playback.iter().map(|(_, is)| *is).collect();
        assert_eq!(virtual_ones, [false, true, true, true]);
        assert_eq!(cables.playback[0].0, speakers().label());
        assert_eq!(cables.playback[2].0, "Line 1 (Virtual Audio Cable)");
    }

    /// Virtual Audio Cable's first line, Eugene Muzychenko's cable: a cable, not VB-Audio's.
    fn virtual_audio_cable() -> Endpoint {
        virtual_endpoint(
            "line1",
            OUT,
            "Line 1 (Virtual Audio Cable)",
            "Line 1",
            "Virtual Audio Cable",
        )
    }

    /// A USB headset's playback endpoint and Bluetooth headphones: real devices besides the
    /// speakers, for the far end's rules.
    pub(crate) fn usb_headset() -> Endpoint {
        Endpoint {
            enumerator: "USB".to_owned(),
            form_factor: Some(5),
            ..endpoint(
                "{0.0.0.00000000}.{usb-headset}",
                OUT,
                "Динамики (FIFINE Microphone)",
                "Динамики",
                "FIFINE Microphone",
            )
        }
    }

    pub(crate) fn bluetooth_headphones() -> Endpoint {
        Endpoint {
            enumerator: "BTHENUM".to_owned(),
            form_factor: Some(3),
            ..endpoint(
                "{0.0.0.00000000}.{bt-headphones}",
                OUT,
                "Наушники (HECATE G2)",
                "Наушники",
                "HECATE G2",
            )
        }
    }

    fn chose(endpoint: &Endpoint, rule: FarRule) -> FarChoice {
        FarChoice::Device {
            id: endpoint.id.clone(),
            rule,
        }
    }

    /// Design §2.1's order: the user's pick, the call application's device, the output lane's,
    /// the communications default, the console default, the last device the output lane played
    /// to, none — each rule taking only a real playback endpoint that is there.
    #[test]
    fn the_far_end_is_the_pick_then_the_call_then_the_output_lane_then_the_defaults_then_the_last()
    {
        let [cable_in, cable_out] = cable();
        let all = vec![
            speakers(),
            fxsound(),
            microphone(),
            usb_headset(),
            bluetooth_headphones(),
            cable_in.clone(),
            cable_out,
        ];
        let calls = vec![usb_headset().id];
        let (headphones, headset, speakers_id) =
            (bluetooth_headphones().id, usb_headset().id, speakers().id);
        let full = FarFacts {
            pick: Some(&headphones),
            calls: &calls,
            output: Some(&speakers_id),
            communications: Some(&headset),
            console: Some(&speakers_id),
            last_output: Some(&speakers_id),
        };
        assert_eq!(
            far_end(&all, &full),
            chose(&bluetooth_headphones(), FarRule::Pick)
        );
        // The pick by its name, as a settings file written by hand may hold it.
        let by_name = FarFacts {
            pick: Some("Наушники (HECATE G2)"),
            ..full
        };
        assert_eq!(
            far_end(&all, &by_name),
            chose(&bluetooth_headphones(), FarRule::Pick)
        );
        // A pick that is not there, or not a real device, is passed over: automatic.
        let (virtual_id, cable_id) = (fxsound().id, cable_in.id.clone());
        for pick in ["{gone}", virtual_id.as_str(), cable_id.as_str(), ""] {
            let facts = FarFacts {
                pick: Some(pick),
                ..full
            };
            assert_eq!(
                far_end(&all, &facts),
                chose(&usb_headset(), FarRule::CallApplication),
                "{pick}"
            );
        }
        let no_pick = FarFacts { pick: None, ..full };
        assert_eq!(
            far_end(&all, &no_pick),
            chose(&usb_headset(), FarRule::CallApplication),
            "the device the call application plays to, over the output lane's"
        );
        let no_call = FarFacts {
            calls: &[],
            ..no_pick
        };
        assert_eq!(
            far_end(&all, &no_call),
            chose(&speakers(), FarRule::OutputLane)
        );
        let no_output = FarFacts {
            output: None,
            ..no_call
        };
        assert_eq!(
            far_end(&all, &no_output),
            chose(&usb_headset(), FarRule::Communications)
        );
        let no_communications = FarFacts {
            communications: None,
            ..no_output
        };
        assert_eq!(
            far_end(&all, &no_communications),
            chose(&speakers(), FarRule::Console)
        );
        let no_console = FarFacts {
            console: None,
            ..no_communications
        };
        assert_eq!(
            far_end(&all, &no_console),
            chose(&speakers(), FarRule::LastOutput)
        );
        let nothing = FarFacts {
            last_output: None,
            ..no_console
        };
        assert_eq!(
            far_end(&all, &nothing),
            FarChoice::Nothing { ambiguous: false },
            "never guessed"
        );
        // A device a rule names that has gone is passed over to the next rule.
        let gone = vec![speakers(), fxsound(), microphone()];
        assert_eq!(
            far_end(&gone, &no_pick),
            chose(&speakers(), FarRule::OutputLane),
            "the call application's device unplugged"
        );
    }

    /// The machine the owner runs: the original FxSound with its "FxSound Speakers" as the
    /// default for every playback role (design r5). Its virtual endpoint is never the far end:
    /// the output lane's device — kept while the lane is held for the original — is, and after a
    /// detach the last one it played to; with neither, nothing.
    #[test]
    fn with_the_original_fxsound_s_device_as_every_default_the_far_end_is_the_output_lane_s_device()
    {
        let all = vec![speakers(), fxsound(), usb_headset(), microphone()];
        let (speakers_id, virtual_id) = (speakers().id, fxsound().id);
        let held = FarFacts {
            output: Some(&speakers_id),
            communications: Some(&virtual_id),
            console: Some(&virtual_id),
            ..FarFacts::default()
        };
        assert_eq!(
            far_end(&all, &held),
            chose(&speakers(), FarRule::OutputLane)
        );
        let detached = FarFacts {
            output: None,
            last_output: Some(&speakers_id),
            ..held
        };
        assert_eq!(
            far_end(&all, &detached),
            chose(&speakers(), FarRule::LastOutput),
            "the virtual defaults skipped"
        );
        let never = FarFacts {
            last_output: None,
            ..detached
        };
        assert_eq!(
            far_end(&all, &never),
            FarChoice::Nothing { ambiguous: false }
        );
        // The output lane's device is never the virtual one, even if a rule were handed it.
        let virtual_output = FarFacts {
            output: Some(&virtual_id),
            ..never
        };
        assert_eq!(
            far_end(&all, &virtual_output),
            FarChoice::Nothing { ambiguous: false }
        );
    }

    /// A call application that plays to several devices at once (Q3-F5): the output lane's device
    /// among them, else the communications default among them, else none, with the pick named as
    /// the remedy — the same facts in any order give the same answer.
    #[test]
    fn a_call_application_on_several_devices_is_told_apart_by_the_output_lane_then_calls_or_not_at_all()
     {
        let all = vec![speakers(), usb_headset(), bluetooth_headphones(), fxsound()];
        let (headphones, headset, speakers_id, virtual_id) = (
            bluetooth_headphones().id,
            usb_headset().id,
            speakers().id,
            fxsound().id,
        );
        let calls = vec![headphones.clone(), headset.clone(), headphones.clone()];
        let reversed: Vec<String> = calls.iter().rev().cloned().collect();
        let facts = FarFacts {
            calls: &calls,
            output: Some(&headphones),
            communications: Some(&headset),
            ..FarFacts::default()
        };
        for calls in [&calls, &reversed] {
            let facts = FarFacts { calls, ..facts };
            assert_eq!(
                far_end(&all, &facts),
                chose(&bluetooth_headphones(), FarRule::CallApplication)
            );
        }
        let elsewhere = FarFacts {
            output: Some(&speakers_id),
            ..facts
        };
        assert_eq!(
            far_end(&all, &elsewhere),
            chose(&usb_headset(), FarRule::CallApplication),
            "the communications default among them"
        );
        let neither = FarFacts {
            communications: Some(&speakers_id),
            ..elsewhere
        };
        assert_eq!(
            far_end(&all, &neither),
            FarChoice::Nothing { ambiguous: true },
            "not guessed: the status asks for the pick"
        );
        // Sessions on virtual endpoints are no candidates: one real device is one candidate.
        let with_virtual = vec![virtual_id, headset.clone()];
        let one = FarFacts {
            calls: &with_virtual,
            ..neither
        };
        assert_eq!(
            far_end(&all, &one),
            chose(&usb_headset(), FarRule::CallApplication)
        );
        // The pick still comes first.
        let picked = FarFacts {
            pick: Some(&speakers_id),
            ..neither
        };
        assert_eq!(far_end(&all, &picked), chose(&speakers(), FarRule::Pick));
    }

    // ---- the sound modes' allowed kinds and the shared-twin guard (S1) --------------------------

    #[test]
    fn the_output_lane_stands_only_on_what_the_effective_entry_allows() {
        let [cable_in, cable_out] = cable();
        let all = [speakers(), fxsound(), cable_in.clone(), cable_out.clone()];
        let owned = [fxsound().id];
        let output = |kinds| {
            plan(&all, kinds, true, None, |_| false)
                .output
                .map(|d| d.render)
        };
        assert_eq!(output(OutputKinds::OtherDriver(&[])), Some(fxsound().id));
        assert_eq!(output(OutputKinds::OtherDriver(&owned)), None, "entry 3's");
        assert_eq!(
            output(OutputKinds::CrossfxDriver(&owned)),
            Some(fxsound().id)
        );
        assert_eq!(output(OutputKinds::CrossfxDriver(&[])), None, "entry 4's");
        assert_eq!(output(OutputKinds::Cables), Some(cable_in.id.clone()));
        assert_eq!(output(OutputKinds::Nothing), None);
        // The input lane takes cables only, whatever the mode; on the speakers' cable it has none.
        let input = |kinds| {
            plan(&all, kinds, true, None, |_| false)
                .input
                .map(|d| d.render)
        };
        assert_eq!(
            input(OutputKinds::OtherDriver(&[])),
            Some(cable_in.id.clone())
        );
        assert_eq!(input(OutputKinds::Nothing), Some(cable_in.id.clone()));
        assert_eq!(input(OutputKinds::Cables), None);
    }

    #[test]
    fn the_effective_entry_gives_the_kinds() {
        let owned = [fxsound().id];
        assert_eq!(
            OutputKinds::of(Some(Entry::FxsoundCrossfx), &owned, &owned),
            OutputKinds::CrossfxDriver(&owned)
        );
        assert_eq!(
            OutputKinds::of(Some(Entry::FxsoundOther), &owned, &owned),
            OutputKinds::OtherDriver(&owned)
        );
        assert_eq!(
            OutputKinds::of(Some(Entry::Cable), &owned, &owned),
            OutputKinds::Cables
        );
        assert_eq!(
            OutputKinds::of(Some(Entry::Apo), &owned, &owned),
            OutputKinds::Nothing
        );
        assert_eq!(OutputKinds::of(None, &owned, &owned), OutputKinds::Nothing);
    }

    #[test]
    fn the_endpoints_give_the_lane_facts_and_auto_keeps_1_0_s_order() {
        let [cable_in, cable_out] = cable();
        let all = [speakers(), fxsound(), cable_in, cable_out];
        let facts = lane_facts(&all, &[]);
        assert_eq!(facts.other_driver, Some(DriverState::Working));
        assert_eq!(facts.crossfx_driver.devnode, None);
        assert!(facts.cable);
        let facts = lane_facts(&all, &[fxsound().id]);
        assert_eq!(facts.other_driver, None);
        assert_eq!(facts.crossfx_driver.devnode, Some(DriverState::Working));
        let facts = lane_facts(&[speakers(), microphone()], &[]);
        assert_eq!(facts, ModeFacts::default());
        // A recording endpoint of a cable alone is no cable to play into.
        let facts = lane_facts(&[speakers(), cable()[1].clone()], &[]);
        assert!(!facts.cable);
        // `auto` on these facts is 1.0's: FxSound's driver first, then the cable.
        assert_eq!(
            plan_auto(&all, true, None, |_| false)
                .output
                .map(|d| d.kind),
            Some(VirtualKind::FxSound)
        );
        assert_eq!(
            plan_auto(&all[2..], true, None, |_| false)
                .output
                .map(|d| d.kind),
            Some(VirtualKind::VbCable)
        );
    }

    #[test]
    fn two_playback_endpoints_into_one_recording_side_are_one_cable() {
        let [cable_in, cable_out] = cable();
        let in_16ch = cable_16ch();
        let all = [
            speakers(),
            microphone(),
            cable_in.clone(),
            in_16ch.clone(),
            cable_out.clone(),
        ];
        assert_eq!(
            capture_twin(&in_16ch, &all).map(|twin| &twin.id),
            Some(&cable_out.id)
        );
        // The speakers on the cable: the microphone has none of its own, and is not told the cable
        // is in the user's use — it is the speakers'.
        let on = plan(&all, OutputKinds::Cables, true, None, |_| false);
        let output = on.output.expect("the speakers on the cable");
        assert_eq!(
            output.render, cable_in.id,
            "\"CrossFX Output\", never the 16-channel one"
        );
        assert_eq!(
            on.input, None,
            "never \"CABLE In 16ch\" beside \"CABLE Input\""
        );
        assert!(!on.input_in_use);
        // Nor does it keep standing on the other way in.
        let kept = plan(&all, OutputKinds::Cables, true, Some(&in_16ch.id), |_| {
            false
        });
        assert_eq!(kept.input, None);
        // The speakers' lane off: the microphone takes the cable.
        let off = plan(&all, OutputKinds::Cables, false, None, |_| false);
        assert_eq!(
            off.input.map(|device| device.capture),
            Some(Some(cable_out.id.clone()))
        );
        // The speakers on FxSound's driver: the microphone takes the cable, as in 1.0.
        let mut with_driver = all.to_vec();
        with_driver.push(fxsound());
        let driver = plan(
            &with_driver,
            OutputKinds::OtherDriver(&[]),
            true,
            None,
            |_| false,
        );
        assert_eq!(
            driver.input.map(|device| device.capture),
            Some(Some(cable_out.id.clone()))
        );
        // A second cable is the microphone's.
        let [second_in, second_out] = cable_2();
        let mut two = all.to_vec();
        two.extend([second_in.clone(), second_out.clone()]);
        let both = plan(&two, OutputKinds::Cables, true, None, |_| false);
        assert_eq!(both.output.map(|device| device.render), Some(cable_in.id));
        assert_eq!(
            both.input.map(|device| (device.render, device.capture)),
            Some((second_in.id, Some(second_out.id)))
        );
    }

    /// `endpoint` renamed as `super::cable_names` does it, with its adapter's name or without.
    fn renamed(endpoint: &Endpoint, name: &str, bare: bool) -> Endpoint {
        let adapter = &endpoint.interface_name;
        Endpoint {
            friendly_name: if bare {
                name.to_owned()
            } else {
                format!("{name} ({adapter})")
            },
            description: name.to_owned(),
            interface_name: if bare { String::new() } else { adapter.clone() },
            adapter_was: bare.then(|| adapter.clone()),
            ..endpoint.clone()
        }
    }

    #[test]
    fn the_names_crossfx_gives_change_nothing_of_what_the_lanes_choose() {
        let [cable_in, cable_out] = cable();
        let [a_in, a_out] = cable_a();
        let before = [cable_16ch(), cable_in, cable_out, a_in, a_out];
        for bare in [false, true] {
            // In the order the lanes would be named in, and in the other.
            for names in [
                [
                    "CrossFX Output 16ch",
                    "CrossFX Output",
                    "CABLE Output",
                    "CABLE-A Input",
                    "CrossFX Input",
                ],
                [
                    "CABLE In 16ch",
                    "CABLE Input",
                    "CrossFX Input",
                    "CrossFX Output",
                    "CABLE-A Output",
                ],
            ] {
                let after: Vec<Endpoint> = before
                    .iter()
                    .zip(names)
                    .map(|(endpoint, name)| renamed(endpoint, name, bare))
                    .collect();
                let chosen = |endpoints: &[Endpoint]| {
                    let plan = plan(endpoints, OutputKinds::Cables, true, None, |_| false);
                    (
                        plan.output.map(|device| device.render),
                        plan.input.map(|device| (device.render, device.capture)),
                    )
                };
                assert_eq!(chosen(&after), chosen(&before));
            }
        }
    }

    #[test]
    fn vb_cable_is_known_by_its_driver_whatever_it_is_called() {
        let nameless = Endpoint {
            parent: Some(Parent {
                service: Some("VBAudioVACMME".to_owned()),
                ..Parent::default()
            }),
            ..virtual_endpoint("{0.0.1.00000000}.{x}", IN, "Voice", "Voice", "")
        };
        assert_eq!(nameless.virtual_kind(), Some(VirtualKind::VbCable));
        assert!(!nameless.may_have_the_effect(), "it is no microphone");
        // A name is believed before the ids, and a bus hardware is on before either.
        let other = Endpoint {
            interface_name: "VB-Audio Cable A".to_owned(),
            ..nameless.clone()
        };
        assert_eq!(other.virtual_kind(), Some(VirtualKind::VbAudioCable));
        let usb = Endpoint {
            enumerator: "USB".to_owned(),
            ..nameless
        };
        assert_eq!(usb.virtual_kind(), None);
        for gone in ["CrossFX Input", "CrossFX Output (VB-Audio Virtual Cable)"] {
            assert!(is_cable_name(gone), "{gone}");
        }
    }
}
