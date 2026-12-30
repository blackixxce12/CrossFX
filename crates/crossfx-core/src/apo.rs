//! Windows 11 APO mode (design rev 4, 1.2.0): the shared constants, the versioned control blob,
//! the heartbeat and the post-DSP meters. Pure and allocation-free on the decode side:
//! `crossfx_apo.dll` links this module into `audiodg.exe`, while the helper, the audio engine and
//! the app use the same definitions so no crate keeps a copy of a GUID, a key or a layout.
//!
//! # The control blob (rev 4, R4-D37)
//!
//! A `VT_BLOB` in the endpoint's CAPX `User` property store under [`APO_CONTEXT_GUID`] and
//! [`APO_PARAMS_FMTID_U128`] / [`APO_PARAMS_PID`]. The container is
//! `{ magic "CFXA", major u16, minor u16, length u32, reserved u32 }` followed by `length` body
//! bytes of which v1.0 is [`APO_BLOB_BODY_LEN_V1_0`] (356) and v1.1 is
//! [`APO_BLOB_BODY_LEN_V1_1`] (388): the frozen v1.0 prefix plus a 32-byte reverb extension
//! (`algorithm`, reserved, seven `f32` acoustic parameters) used when `mode_reverb` carries
//! [`ModeReverb::Custom`]. Same major with a higher minor: the known prefix is decoded and the
//! tail ignored. A v1.0 reader (minor 0) knows no custom reverb tag and so takes tag 2 as
//! [`ModeReverb::Off`]; unknown tags always decode as `Off`. v1.2 ([`APO_BLOB_BODY_LEN_V1_2`]) adds
//! the calibration, the soft stop and the test sound behind them (`crate::apo_stages`), and v1.3
//! ([`APO_BLOB_BODY_LEN_V1_3`]) the tuning by ear. Any other major, a truncated or
//! oversized blob, a bad length or a malformed body decodes to `None`, which the effect treats as
//! **disengaged** (never as "keep the previous snapshot"). There is no unleased blob:
//! `renewed_at == 0`, `lease_ms == 0` or a `renewed_at` in the future is stale.
//!
//! The real-time side enforces the lease as a frame budget: the non-RT side computes the frames
//! left from `lease_ms` and `now - renewed_at` at the locked rate and hands them to `APOProcess`,
//! which only subtracts the frames it processes. The writer renews every 2 s with a 10 s lease.

pub use crate::apo_stages::*;
use crate::messages::{DspParams, InputDspParams, ModeReverb};
use crate::{Effect, eq};

/// Minimum Windows build that ships the CAPX APO interfaces (`IAudioSystemEffects3`,
/// `IAudioProcessingObjectNotifications`, `IAudioSystemEffectsPropertyStore`): Windows 11 21H2.
pub const WIN11_MIN_BUILD: u32 = 22_000;

/// Whether this build ships the APO at all (rev 4 R4-D45): `false` turns entry 1 into
/// `not_in_this_version` and is what a build without the APO files and helper ships with. The
/// release-gate record (`packaging/windows/apo/release-gate.toml`) gates this constant in the
/// packaging tests; it is `true` for 1.2.0's code until the gate says otherwise.
pub const APO_SHIPPED: bool = true;
/// Whether `auto` may choose the APO when it is usable (rev 4 R4-D42/D45): requires the release
/// gate's E1b, P10 and L11 results. Explicit `audio_mode = apo` runs regardless of this constant
/// when the facts are usable.
pub const APO_DEFAULT_ON: bool = true;

/// The microphone (capture) APO build constant (`mic_apo` in the release-gate record,
/// design rev 4 §6.4/§11.5): whether the capture object ships and which processing mode it
/// handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MicApo {
    /// The capture object processes the DEFAULT instance; its mode list is `{DEFAULT}`.
    Default,
    /// The mode list is `{DEFAULT, COMMUNICATIONS}` and the COMMUNICATIONS instance processes
    /// (the E1b-AEC `communications_only` outcome).
    CommunicationsOnly,
    /// No capture object is registered or created.
    None,
}

impl MicApo {
    /// The mode-list outcome name of the release-gate record.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::CommunicationsOnly => "communications_only",
            Self::None => "none",
        }
    }

    /// Whether the capture APO exists at all for this build.
    #[must_use]
    pub const fn shipped(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// The build's microphone-APO constant, matched to the release-gate record by tests: W12's
/// candidate build is `Default` (E1b-AEC M1 passed in DEFAULT, M4/M7/M8/M9 passed).
pub const MIC_APO: MicApo = MicApo::Default;

/// The sample rates the microphone effect processes, in Hz. Its voice chain and canceller always
/// run at 48 kHz; any other rate is converted on the way in and back on the way out.
pub const APO_CAPTURE_MIN_RATE: u32 = 8_000;
/// See [`APO_CAPTURE_MIN_RATE`].
pub const APO_CAPTURE_MAX_RATE: u32 = 384_000;
/// The most channels of a microphone the effect processes. The voice is taken from one or two of
/// them and written to all; a device with more is passed through.
pub const APO_CAPTURE_MAX_CHANNELS: u32 = 8;

/// Whether the microphone effect processes a stream of `channels` channels: the one rule for the
/// effect, for the helper that sets it up and for the engine that offers it.
#[must_use]
pub const fn capture_channels_in_scope(channels: u32) -> bool {
    channels >= 1 && channels <= APO_CAPTURE_MAX_CHANNELS
}

/// Which default device Windows follows for the capture APO's echo reference (E1b-AEC M2's
/// recorded `ref_role`; unknown reads as console, the documented default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefRole {
    /// The default output (console) device; also the wording for `Unknown`.
    Console,
    /// The default communications device.
    Communications,
    /// M2 was inconclusive: the wording names the console device.
    Unknown,
}

impl RefRole {
    /// The release-gate record name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Communications => "communications",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the hover text names the communications device.
    #[must_use]
    pub const fn names_communications(self) -> bool {
        matches!(self, Self::Communications)
    }
}

/// The build's `ref_role` constant (E1b-AEC: `unknown` — M2 inconclusive, console wording).
pub const REF_ROLE: RefRole = RefRole::Unknown;

/// Whether browsers were observed opening the microphone RAW (E1b-AEC M6's `browser_raw`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowserRaw {
    /// Browsers bypassed the effect RAW (or M6 was not performed): the hint names browsers.
    True,
    /// M6 showed browsers' capture processed: the variant without the browser example.
    False,
    /// M6 not performed: the variant with the browser example.
    Unknown,
}

impl BrowserRaw {
    /// The release-gate record name (the record spells it `"true"`, `"false"`, `"unknown"`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::True => "true",
            Self::False => "false",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the RAW hint and the Details dialog name browsers as the example.
    #[must_use]
    pub const fn names_browsers(self) -> bool {
        !matches!(self, Self::False)
    }
}

/// The build's `browser_raw` constant (E1b-AEC: `true`).
pub const BROWSER_RAW: BrowserRaw = BrowserRaw::True;

/// Whether a locked capture instance in `mode` (a `u128` GUID; `0` is a zero mode treated as
/// [`MODE_DEFAULT`]) processes under `mic_apo`. A RAW stream meets the effect only where the
/// microphone's mode list names RAW, so an object made for one is there to process it.
#[must_use]
pub const fn mic_apo_processes(mode_guid: u128, mic_apo: MicApo) -> bool {
    match mic_apo {
        MicApo::None => false,
        MicApo::Default => {
            mode_guid == 0 || mode_guid == MODE_DEFAULT_U128 || mode_guid == MODE_RAW_U128
        }
        MicApo::CommunicationsOnly => mode_guid == MODE_COMMUNICATIONS_U128,
    }
}

/// `PKEY_FX_Association`-style effect-pack association value actually written on Windows 11
/// microphones (Voice Clarity link observed on the owner's PC: `SWD\DRIVERENUM\{96bedf2c-…}
/// #VocaEffectPack&…`). Read in addition to the `,27`/`,28` name/state pair.
pub const PKEY_CAPTURE_EFFECT_PACK_ASSOCIATION: &str = "{9e6136e0-57ab-4949-b57a-3627be142855},100";
/// Exact known Voice Clarity pack identifier prefix (case-insensitive; the suffix after
/// `#VocaEffectPack` is an instance tag such as `&1&879E6FE&0`).
pub const VOICE_CLARITY_PACK_PREFIX: &str =
    r"swd\driverenum\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#vocaeffectpack";
/// Whether `name` is Windows' own default microphone effect pack (Voice Clarity), the only
/// active capture effect pack that leaves a microphone eligible (helper and engine share this
/// predicate): fail closed for any unknown, vendor or empty name. Narrow exact allowlist only:
/// no substring match on a human-readable name (a vendor pack called "Voice Clarity" is not
/// Microsoft's), and the real owner-PC association value is recognised by its exact device id.
#[must_use]
pub fn is_windows_default_mic_pack(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Synthetic fixture spelling used by the tests/fakes (exact, not substring).
    if matches!(lower.as_str(), "windows_default" | "windows_default_mic") {
        return true;
    }
    // Real Windows 11 Voice Clarity association value: exact device-id prefix, optional
    // instance suffix made of `&`-separated ASCII tokens only.
    if let Some(rest) = lower.strip_prefix(VOICE_CLARITY_PACK_PREFIX) {
        return rest.is_empty()
            || rest.strip_prefix('&').is_some_and(|tail| {
                !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'&')
            });
    }
    // Exact known IDs/names only (case-insensitive), never a substring.
    matches!(
        lower.as_str(),
        "96bedf2c-18cb-4a15-b821-5e95ed0fea61"
            | "{96bedf2c-18cb-4a15-b821-5e95ed0fea61}"
            | "voiceclarity"
            | "voice_clarity"
    )
}

/// Normalise a microphone endpoint identifier to the bare braced endpoint GUID used as the
/// registry key (`MMDevices\Audio\Capture\{guid}`). Accepts either a bare braced GUID or the full
/// WASAPI endpoint id `{0.0.1.00000000}.{guid}` (the part after the last dot). Anything else is
/// rejected (fail closed).
#[must_use]
pub fn canonical_endpoint_guid(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if is_braced_guid(trimmed) {
        return Some(trimmed.to_owned());
    }
    let (_, tail) = trimmed.rsplit_once('.')?;
    is_braced_guid(tail).then(|| tail.to_owned())
}

fn is_braced_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 38 || bytes[0] != b'{' || bytes[37] != b'}' {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate().take(37).skip(1) {
        let is_hyphen = matches!(index, 9 | 14 | 19 | 24);
        if is_hyphen {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// The capture APO's mode list (`{d3993a3f-…},6`) values for `mic_apo` (design rev 4 §6.4):
/// `{DEFAULT}` for `Default`, `{DEFAULT, COMMUNICATIONS}` for `CommunicationsOnly`.
#[must_use]
pub fn capture_mode_list(mic_apo: MicApo) -> Vec<String> {
    match mic_apo {
        MicApo::None => Vec::new(),
        MicApo::Default => vec![MODE_DEFAULT.to_owned()],
        MicApo::CommunicationsOnly => {
            vec![MODE_DEFAULT.to_owned(), MODE_COMMUNICATIONS.to_owned()]
        }
    }
}

/// File name of the render APO DLL in `%ProgramFiles%\CrossFX\`.
pub const APO_DLL_NAME: &str = "crossfx_apo.dll";
/// File name of the elevated APO helper in `%ProgramFiles%\CrossFX\`.
pub const APO_SETUP_EXE: &str = "crossfx-apo-setup.exe";

/// Admin-only journal of the APO helper (rev 3 §4.2; protected DACL).
pub const APO_JOURNAL_KEY: &str = r"SOFTWARE\CrossFX\Engine";
/// Readable state the helper keeps for the app and `--status` (rev 4 R4-D41).
pub const APO_STATE_KEY: &str = r"SOFTWARE\CrossFX\EngineState";
/// Fixed name of the hidden SYSTEM scheduled task running `crossfx-apo-setup task-c` (capture
/// APO removal; plan 2.3): never dynamic and never carries user-controlled arguments.
pub const ENGINE_REPAIR_TASK_NAME: &str = "CrossFX Engine Repair";
/// The `mic_apo_due` of `HKCU\Software\CrossFX\Mode` while a virtual cable carries the microphone:
/// the one word that has that task take the capture APO off. An absent, empty or damaged value
/// does not, so that none of them costs what only another administrator prompt brings back.
pub const MIC_ON_CABLE: &str = "cable";

/// Fixed render APO CLSID, `{91BC3E81-F29D-42B3-BA25-D4B37A334F0A}`. Fixed across releases
/// (D12); the other AI's removed `{4A7F2C81-…}` class is never used.
pub const CLSID_RENDER_APO_U128: u128 = 0x91BC_3E81_F29D_42B3_BA25_D4B3_7A33_4F0A;
/// [`CLSID_RENDER_APO_U128`] in braced registry form.
pub const CLSID_RENDER_APO: &str = "{91BC3E81-F29D-42B3-BA25-D4B37A334F0A}";
/// CAPX context GUID of CrossFX's property keys, `{26D96DA3-889A-428C-AF87-43F63C8EAB7A}`.
pub const APO_CONTEXT_GUID_U128: u128 = 0x26D9_6DA3_889A_428C_AF87_43F6_3C8E_AB7A;
/// [`APO_CONTEXT_GUID_U128`] in braced registry form.
pub const APO_CONTEXT_GUID: &str = "{26D96DA3-889A-428C-AF87-43F63C8EAB7A}";
/// Non-controllable discovery GUID reported by `GetEffectsList`, `{E8BCF830-411E-4E16-8B82-EA21E4BDDE84}`.
pub const APO_DISCOVERY_GUID_U128: u128 = 0xE8BC_F830_411E_4E16_8B82_EA21_E4BD_DE84;
/// [`APO_DISCOVERY_GUID_U128`] in braced registry form.
pub const APO_DISCOVERY_GUID: &str = "{E8BCF830-411E-4E16-8B82-EA21E4BDDE84}";
/// Property FMTID of CrossFX's CAPX values, `{A25D3749-77F6-4870-A404-01E60533DB2B}`.
pub const APO_PARAMS_FMTID_U128: u128 = 0xA25D_3749_77F6_4870_A404_01E6_0533_DB2B;
/// Property PID of the control blob in the `User` store (`VT_BLOB`).
pub const APO_PARAMS_PID: u32 = 2;
/// Property PID of the heartbeat in the `Volatile` store (`VT_BLOB`).
pub const APO_HEARTBEAT_PID: u32 = 3;
/// Property PID of the meters in the `Volatile` store (`VT_BLOB`).
pub const APO_METERS_PID: u32 = 4;

/// Fixed capture APO CLSID, "CrossFX microphone", `{7C4E2A91-5B63-4D8F-9E12-A6D3F0C4B8E7}`
/// (design rev 4 §6.4/plan O1; never the E1b spike's `{D45300D6-…}`).
pub const CLSID_CAPTURE_APO_U128: u128 = 0x7C4E_2A91_5B63_4D8F_9E12_A6D3_F0C4_B8E7;
/// [`CLSID_CAPTURE_APO_U128`] in braced registry form.
pub const CLSID_CAPTURE_APO: &str = "{7C4E2A91-5B63-4D8F-9E12-A6D3F0C4B8E7}";
/// Non-controllable discovery GUID reported by the capture object's `GetEffectsList` (and never
/// an AEC GUID), `{6F2B8C14-3E7A-4D95-A1C6-2B9E5D7F0A38}`.
pub const APO_CAPTURE_DISCOVERY_GUID_U128: u128 = 0x6F2B_8C14_3E7A_4D95_A1C6_2B9E_5D7F_0A38;
/// [`APO_CAPTURE_DISCOVERY_GUID_U128`] in braced registry form.
pub const APO_CAPTURE_DISCOVERY_GUID: &str = "{6F2B8C14-3E7A-4D95-A1C6-2B9E5D7F0A38}";
/// Property FMTID of the capture APO's CAPX values, `{B6E2C4D1-9A57-4F38-8C20-5D1E7A9B3F64}`.
pub const APO_CAPTURE_FMTID_U128: u128 = 0xB6E2_C4D1_9A57_4F38_8C20_5D1E_7A9B_3F64;
/// Property PID of the capture control blob in the `User` store (`VT_BLOB`).
pub const APO_CAPTURE_PARAMS_PID: u32 = 2;
/// Property PID of the capture heartbeat in the `Volatile` store (`VT_BLOB`).
pub const APO_CAPTURE_HEARTBEAT_PID: u32 = 3;
/// Property PID of the heartbeat of the object of the RAW mode. Windows makes an object for
/// every mode in use, so a RAW and a DEFAULT one may run at once: with one value between them
/// each would hide the other.
pub const APO_CAPTURE_RAW_HEARTBEAT_PID: u32 = 5;
/// Property PID of the DEFAULT object's live meters in the `Volatile` store (`VT_BLOB`).
pub const APO_CAPTURE_METERS_PID: u32 = 4;
/// Property PID of the RAW object's live meters.
pub const APO_CAPTURE_RAW_METERS_PID: u32 = 6;
/// The mode code ([`ApoCaptureHeartbeat::mode`]) of a RAW object.
pub const APO_CAPTURE_MODE_RAW: u32 = 3;
/// `PKEY_CompositeFX_ModeEffectClsid`: `{d04e05a6-…},14` — the microphone's MFX composite
/// (the capture CLSID is its sole entry).
pub const PKEY_COMPOSITE_MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14";
/// `PKEY_MFX_ProcessingModes_Supported_For_Streaming`: `{d3993a3f-…},6` — the capture mode list.
pub const PKEY_CAPTURE_MFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6";
/// The FMTID of the capture "all CLSID lists" (`{d04e05a6-…}`).
pub const PKEY_CAPTURE_CLSID_LISTS_FMTID: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";
/// PIDs of every `{d04e05a6-…}` capture CLSID list that must be empty for eligibility: legacy
/// pre/post-mix (1, 2) and the stream/mode/endpoint/keyword/offload single and composite lists
/// (5..=20). `,14` (the composite MFX) is the one we write.
pub const CAPTURE_CLSID_LIST_PIDS: [u32; 18] = [
    1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
];
/// The PIDs among [`CAPTURE_CLSID_LIST_PIDS`] that must be completely empty (`,14` may hold only
/// the capture CLSID on an idempotent re-registration).
pub const CAPTURE_EMPTY_CLSID_LIST_PIDS: [u32; 17] =
    [1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20];

/// Window's audio signal processing modes (`ksmedia.h`) the effect checks against.
pub const MODE_DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// `AUDIO_SIGNALPROCESSINGMODE_DEFAULT` as `u128`.
pub const MODE_DEFAULT_U128: u128 = 0xC18E_2F7E_933D_4965_B7D1_1EEF_228D_2AF3;
/// `AUDIO_SIGNALPROCESSINGMODE_RAW`.
pub const MODE_RAW: &str = "{9E90EA20-B493-4FD1-A1A8-7E1361A956CF}";
/// `AUDIO_SIGNALPROCESSINGMODE_RAW` as `u128`.
pub const MODE_RAW_U128: u128 = 0x9E90_EA20_B493_4FD1_A1A8_7E13_61A9_56CF;
/// `AUDIO_SIGNALPROCESSINGMODE_COMMUNICATIONS`.
pub const MODE_COMMUNICATIONS: &str = "{98951333-B9CD-48B1-A0A3-FF40682D73F7}";
/// `AUDIO_SIGNALPROCESSINGMODE_COMMUNICATIONS` as `u128`.
pub const MODE_COMMUNICATIONS_U128: u128 = 0x9895_1333_B9CD_48B1_A0A3_FF40_682D_73F7;
/// `AUDIO_SIGNALPROCESSINGMODE_SPEECH`.
pub const MODE_SPEECH: &str = "{FC1CFC9B-B9D6-4CFA-B5E0-4BB2166878B2}";
/// `AUDIO_SIGNALPROCESSINGMODE_SPEECH` as `u128`.
pub const MODE_SPEECH_U128: u128 = 0xFC1C_FC9B_B9D6_4CFA_B5E0_4BB2_1668_78B2;
/// `AUDIO_SIGNALPROCESSINGMODE_MEDIA`.
pub const MODE_MEDIA: &str = "{4780004E-7133-41D8-8C74-660DADD2C0EE}";
/// `AUDIO_SIGNALPROCESSINGMODE_MEDIA` as `u128`.
pub const MODE_MEDIA_U128: u128 = 0x4780_004E_7133_41D8_8C74_660D_ADD2_C0EE;
/// `AUDIO_SIGNALPROCESSINGMODE_MOVIE`.
pub const MODE_MOVIE: &str = "{B26FEB0D-EC94-477C-9494-D1AB8E753F6E}";
/// `AUDIO_SIGNALPROCESSINGMODE_MOVIE` as `u128`.
pub const MODE_MOVIE_U128: u128 = 0xB26F_EB0D_EC94_477C_9494_D1AB_8E75_3F6E;

/// `PKEY_CompositeFX_EndpointEffectClsid`: `{d04e05a6-…},15` (the EFX composite, 1.2.0's slot).
pub const PKEY_COMPOSITE_FX_ENDPOINT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15";
/// `PKEY_FX_EndpointEffectClsid`: `{d04e05a6-…},7` (the EFX single list, never written).
pub const PKEY_FX_ENDPOINT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
/// `PKEY_EFX_ProcessingModes_Supported_For_Streaming`: `{d3993a3f-…},7`.
pub const PKEY_EFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},7";
/// `PKEY_AudioEndpoint_Disable_SysFx` (read only for eligibility; never written).
pub const PKEY_DISABLE_SYSFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

/// Hardware bus enumerators eligible for the effect (rev 3 §4.1 item 2).
pub const HARDWARE_ENUMERATORS: [&str; 8] = [
    "USB",
    "HDAUDIO",
    "PCI",
    "INTELAUDIO",
    "ACPI",
    "1394",
    "BTHENUM",
    "BTHHFENUM",
];

// -------------------------------------------------------------------------------------------------
// The control blob
// -------------------------------------------------------------------------------------------------

/// Container magic of the render control blob.
pub const APO_BLOB_MAGIC: [u8; 4] = *b"CFXA";
/// Major version understood by this build (different major: disengaged).
pub const APO_BLOB_MAJOR: u16 = 1;
/// Minor version of the frozen v1.0 body (no custom reverb extension).
pub const APO_BLOB_MINOR_V1_0: u16 = 0;
/// Minor version that adds the 32-byte reverb extension after the v1.0 body.
pub const APO_BLOB_MINOR_V1_1: u16 = 1;
/// Minor version that adds the calibration, the soft stop and the test sound after the v1.1 body
/// ([`ApoStages`]).
pub const APO_BLOB_MINOR_V1_2: u16 = 2;
/// Minor version that adds the tuning by ear after the v1.2 body, and the sweep to the test sounds
/// (1.3.5).
pub const APO_BLOB_MINOR_V1_3: u16 = 3;
/// Highest minor version this build knows and may write. Every encoded blob carries the minimal
/// minor its body needs ([`ApoControlBlob::required_minor`]): v1.0 (372 bytes) for Off and Hall,
/// v1.1 (404 bytes) for a [`ModeReverb::Custom`] snapshot, v1.2 (1160 bytes) only with something in
/// its [`ApoStages`], v1.3 (1492 bytes) only with a tuning by ear among it.
pub const APO_BLOB_MINOR: u16 = APO_BLOB_MINOR_V1_3;
/// Header bytes: magic (4) + major (2) + minor (2) + length (4) + reserved (4).
pub const APO_BLOB_HEADER_LEN: usize = 16;
/// Body bytes of blob v1.0 (the parameters, lease and events of this design).
pub const APO_BLOB_BODY_LEN_V1_0: usize = 356;
/// Bytes of the v1.1 reverb extension: algorithm `u8`, 3 reserved, seven little-endian `f32`
/// (`rt60_s`, `pre_delay_ms`, `wet_db`, `damping_hz`, `hp_hz`, `lp_hz`, `stereo_width`).
pub const APO_BLOB_REVERB_EXT_LEN: usize = 32;
/// Body bytes of blob v1.1: the v1.0 body followed by [`APO_BLOB_REVERB_EXT_LEN`].
pub const APO_BLOB_BODY_LEN_V1_1: usize = APO_BLOB_BODY_LEN_V1_0 + APO_BLOB_REVERB_EXT_LEN;
/// Largest container the effect reads (rev 3 §3.2).
pub const APO_BLOB_MAX_LEN: usize = 4_096;
/// Lease a writer puts in a blob: 10 s.
pub const APO_LEASE_MS: u32 = 10_000;
/// Smallest accepted `lease_ms` (values outside the range are stale, never clamped).
pub const APO_LEASE_MIN_MS: u32 = 2_000;
/// Largest accepted `lease_ms` (values outside the range are stale, never clamped).
pub const APO_LEASE_MAX_MS: u32 = 30_000;
/// How often CrossFX's audio control thread renews the lease: 2 s.
pub const APO_RENEW_MS: u64 = 2_000;
/// Highest blob minor version whose fields this build of the APO decodes and applies: v1.3
/// (`APO_BLOB_MINOR_V1_3`, the tuning by ear and the sweep). A blob written with a higher minor is
/// decoded as its known prefix and the tail is ignored; the effect's heartbeat reports
/// `applied_minor = min(blob.minor, APO_BLOB_KNOWN_MINOR)` so writers and the UI know which
/// minor's fields actually took effect. Fields added for a later minor must be gated on
/// `APO_BLOB_KNOWN_MINOR >= <that minor>` (both in the decoder and in the UI that offers the
/// feature) rather than trusted from the writer's header minor.
pub const APO_BLOB_KNOWN_MINOR: u16 = APO_BLOB_MINOR_V1_3;

/// The fixed event counter slots of a control blob (each a monotonic counter, 0 = never sent).
pub const APO_EVENT_SLOTS: usize = 8;
/// `DspEvent::ResetFilterState`.
pub const APO_EVENT_RESET_FILTER_STATE: usize = 0;
/// `DspEvent::ResetSpectrum`.
pub const APO_EVENT_RESET_SPECTRUM: usize = 1;
/// `DspEvent::ResetProcessedTime`.
pub const APO_EVENT_RESET_PROCESSED_TIME: usize = 2;
/// `DspEvent::ReverbTail(TailEnd::Stopped)`.
pub const APO_EVENT_REVERB_TAIL_STOPPED: usize = 3;
/// `DspEvent::ReverbTail(TailEnd::Moved)`.
pub const APO_EVENT_REVERB_TAIL_MOVED: usize = 4;

/// The render control blob as a writer fills it and as the effect decodes it.
///
/// `Copy` with fixed arrays: the RT side receives it through a triple buffer unchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApoControlBlob {
    /// Whether CrossFX asks for processing. `false` = bit-exact delayed pass-through.
    pub engaged: bool,
    /// Bumped by the writer on every write, renewals included.
    pub generation: u32,
    /// UTC `FILETIME` (100 ns ticks since 1601-01-01) of the last renewal; 0 = invalid/stale.
    pub renewed_at: u64,
    /// Lease length in ms (only 2 000–30 000 is valid; 0 or anything else is stale).
    pub lease_ms: u32,
    /// Bumped when the filter state must be reset (`DspEvent::ResetFilterState`).
    pub reset_filter_seq: u64,
    /// Monotonic event counters (see `APO_EVENT_*`); unknown slots are ignored.
    pub events: [u32; APO_EVENT_SLOTS],
    /// The DSP snapshot.
    pub params: DspParams,
    /// What plays besides the presets' chain (v1.2): the calibration, the soft stop, a test sound.
    pub stages: ApoStages,
    /// Header minor version this blob was encoded with / decoded from (0 in v1.0 writers).
    pub minor: u16,
    /// Set by the non-RT side after decoding: frames the RT side may still process under the
    /// lease. Not encoded; recomputed at every publication (`0` for a stale or future blob).
    pub budget_frames: u64,
}

impl Default for ApoControlBlob {
    fn default() -> Self {
        Self {
            engaged: false,
            generation: 0,
            renewed_at: 0,
            lease_ms: 0,
            reset_filter_seq: 0,
            events: [0; APO_EVENT_SLOTS],
            params: DspParams::default(),
            stages: ApoStages::default(),
            minor: 0,
            budget_frames: 0,
        }
    }
}

impl ApoControlBlob {
    /// Whether the lease is valid at `now_filetime`: `renewed_at` non-zero, `lease_ms` in the
    /// accepted 2 000–30 000 ms range, `now >= renewed_at` (any future stamp is stale, however
    /// small the skew) and the elapsed time within the lease.
    #[must_use]
    pub fn lease_active(&self, now_filetime: u64) -> bool {
        if self.renewed_at == 0 || !valid_lease_ms(self.lease_ms) {
            return false;
        }
        let Some(elapsed) = now_filetime.checked_sub(self.renewed_at) else {
            // `now < renewed_at`: a stamp from the future is stale, never trusted.
            return false;
        };
        let lease_ticks = u64::from(self.lease_ms).saturating_mul(10_000);
        elapsed <= lease_ticks
    }

    /// Whether the effect may engage: `engaged` and a valid lease.
    #[must_use]
    pub fn effective_engaged(&self, now_filetime: u64) -> bool {
        self.engaged && self.lease_active(now_filetime)
    }

    /// The frames the RT side may process under the lease at `now_filetime` and `rate` Hz:
    /// the remaining lease ticks scaled to frames; 0 when stale or `engaged` is false? The
    /// budget is about the lease only; `engaged` is checked separately.
    #[must_use]
    pub fn remaining_frames(&self, now_filetime: u64, rate: u32) -> u64 {
        if !self.lease_active(now_filetime) || rate == 0 {
            return 0;
        }
        let Some(elapsed) = now_filetime.checked_sub(self.renewed_at) else {
            return 0;
        };
        let lease_ticks = u64::from(self.lease_ms).saturating_mul(10_000);
        let remaining_ticks = lease_ticks.saturating_sub(elapsed);
        // ticks (100 ns) * frames/s / 10_000_000 ticks/s
        remaining_ticks
            .saturating_mul(u64::from(rate))
            .checked_div(10_000_000)
            .unwrap_or(0)
    }

    /// A copy of this blob made effective at `now_filetime`: stale or future leases become
    /// disengaged and lose their budget, and a live one carries the frames left.
    #[must_use]
    pub fn published_at(&self, now_filetime: u64, rate: u32) -> Self {
        let active = self.lease_active(now_filetime);
        let mut out = *self;
        out.engaged = self.engaged && active;
        out.budget_frames = if active {
            self.remaining_frames(now_filetime, rate)
        } else {
            0
        };
        out
    }

    /// The same blob with one more frame-budget charge: returns the budget after charging
    /// `frames`, or `None` when the budget is exhausted (the RT side must then pass through).
    #[must_use]
    pub fn charge_budget(&self, frames: u64) -> Option<u64> {
        self.budget_frames.checked_sub(frames)
    }

    /// Whether the effect has to process under it: engaged, and the power is on, which switches the
    /// calibration and a test sound with the presets. The lease is not looked at: see
    /// [`Self::published_at`].
    #[must_use]
    pub fn wants_processing(&self) -> bool {
        self.engaged && self.params.power
    }

    /// The least minor version that carries it whole.
    #[must_use]
    pub fn required_minor(&self) -> u16 {
        if self.stages.is_empty() {
            required_blob_minor(&self.params)
        } else if self.stages.is_tuned() {
            APO_BLOB_MINOR_V1_3
        } else {
            APO_BLOB_MINOR_V1_2
        }
    }

    /// Bump one event slot (wrapping to 1 through 0, so 0 always means never sent).
    pub fn bump_event(&mut self, slot: usize) {
        if let Some(counter) = self.events.get_mut(slot) {
            *counter = counter.wrapping_add(1);
            if *counter == 0 {
                *counter = 1;
            }
        }
    }
}

/// Whether a lease length is one this protocol accepts (2 000–30 000 ms); 0 and anything
/// outside the range mean stale.
#[inline]
const fn valid_lease_ms(ms: u32) -> bool {
    ms >= APO_LEASE_MIN_MS && ms <= APO_LEASE_MAX_MS
}

/// The least blob minor version whose body can carry `params` alone: v1.1 only for a
/// [`ModeReverb::Custom`] snapshot (the 32-byte reverb extension), v1.0 for everything else.
#[must_use]
pub const fn required_blob_minor(params: &DspParams) -> u16 {
    match params.mode_reverb {
        ModeReverb::Custom(_) => APO_BLOB_MINOR_V1_1,
        ModeReverb::Off | ModeReverb::Hall { .. } => APO_BLOB_MINOR_V1_0,
    }
}

/// Encode a control blob with the minimal minor its body needs
/// ([`ApoControlBlob::required_minor`]): v1.0 (header + [`APO_BLOB_BODY_LEN_V1_0`], 372 bytes) for
/// Off and Hall, v1.1 (header + [`APO_BLOB_BODY_LEN_V1_1`], 404 bytes) for a `Custom` reverb, v1.2
/// (header + [`APO_BLOB_BODY_LEN_V1_2`], 1160 bytes) with [`ApoStages`] to carry, v1.3 (1492 bytes) with a tuning by ear among them. The blob's `minor` field is
/// ignored on encode: a writer cannot accidentally require v1.1 (and an APO build with only the
/// v1.0 reader) for a snapshot the v1.0 layout already carries. The v1.0 layout stays the frozen
/// wire table of rev 4 R4-D37 and the v1.1 extension is the explicit reverb slot.
#[must_use]
pub fn encode_apo_blob(blob: &ApoControlBlob) -> Vec<u8> {
    let custom = match blob.params.mode_reverb {
        ModeReverb::Custom(params) => Some(params.sanitised()),
        _ => None,
    };
    let minor = blob.required_minor();
    let extended = minor >= APO_BLOB_MINOR_V1_1;
    let staged = minor >= APO_BLOB_MINOR_V1_2;
    let body_len = if minor >= APO_BLOB_MINOR_V1_3 {
        APO_BLOB_BODY_LEN_V1_3
    } else if staged {
        APO_BLOB_BODY_LEN_V1_2
    } else if extended {
        APO_BLOB_BODY_LEN_V1_1
    } else {
        APO_BLOB_BODY_LEN_V1_0
    };
    let mut out = Vec::with_capacity(APO_BLOB_HEADER_LEN + body_len);
    out.extend_from_slice(&APO_BLOB_MAGIC);
    out.extend_from_slice(&APO_BLOB_MAJOR.to_le_bytes());
    out.extend_from_slice(&minor.to_le_bytes());
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes()); // reserved
    debug_assert_eq!(out.len(), APO_BLOB_HEADER_LEN);
    out.push(u8::from(blob.engaged));
    out.extend_from_slice(&blob.generation.to_le_bytes());
    out.extend_from_slice(&blob.renewed_at.to_le_bytes());
    out.extend_from_slice(&blob.lease_ms.to_le_bytes());
    out.extend_from_slice(&blob.reset_filter_seq.to_le_bytes());
    for slot in blob.events {
        out.extend_from_slice(&slot.to_le_bytes());
    }
    let p = &blob.params;
    out.push(u8::from(p.power));
    out.push(u8::from(p.mute));
    out.push(u8::from(p.eq_on));
    out.push(p.num_bands);
    out.push(match p.compat {
        crate::messages::DspCompat::Linux => 0,
        crate::messages::DspCompat::Windows => 1,
    });
    match p.mode_reverb {
        ModeReverb::Off => {
            out.push(0);
            out.push(0);
        }
        ModeReverb::Hall { strength } => {
            out.push(1);
            out.push(crate::reverb::clamp_strength(strength));
        }
        ModeReverb::Custom(params) => {
            out.push(2);
            out.push(crate::reverb::clamp_strength(params.strength));
        }
    }
    for &v in &p.effects {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for &v in &p.band_center_hz {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for &v in &p.band_boost_db {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&p.filter_q.to_le_bytes());
    out.extend_from_slice(&p.master_gain_db.to_le_bytes());
    out.extend_from_slice(&p.balance.to_le_bytes());
    out.extend_from_slice(&p.volume_leveling_db.to_le_bytes());
    if extended {
        if let Some(params) = custom {
            out.push(params.algorithm.to_u8());
            out.extend_from_slice(&[0_u8; 3]);
            for value in [
                params.rt60_s,
                params.pre_delay_ms,
                params.wet_db,
                params.damping_hz,
                params.hp_hz,
                params.lp_hz,
                params.stereo_width,
            ] {
                out.extend_from_slice(&value.to_le_bytes());
            }
        } else {
            out.extend_from_slice(&[0_u8; APO_BLOB_REVERB_EXT_LEN]);
        }
    }
    if staged {
        blob.stages.encode(&mut out);
    }
    debug_assert_eq!(out.len(), APO_BLOB_HEADER_LEN + body_len);
    out
}

/// `IMAGE_FILE_MACHINE_AMD64` from a PE COFF header (`winnt.h`).
pub const PE_MACHINE_AMD64: u16 = 0x8664;

/// The PE COFF machine field of a DOS/PE image header in `bytes`, or `None` when the bytes are
/// not a PE image (short, no `MZ`, bad `e_lfanew`, no `PE\0\0` signature). Reads at most the
/// header fields it needs; never panics.
#[must_use]
pub fn pe_machine_from_bytes(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return None;
    }
    let offset = u32::from_le_bytes(bytes[0x3c..0x40].try_into().ok()?) as usize;
    let header = bytes.get(offset..offset.checked_add(6)?)?;
    if &header[0..4] != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes([header[4], header[5]]))
}

/// The PE COFF machine field of the file at `path` (the first 4 KiB are read), or `None` when
/// the file cannot be opened or is not a PE image. Best-effort read-only helper for the
/// registration probe and the self-test.
#[must_use]
pub fn pe_machine_of_file(path: &std::path::Path) -> Option<u16> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buffer = [0_u8; 4096];
    let mut len = 0_usize;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(_) => return None,
        }
    }
    pe_machine_from_bytes(&buffer[..len])
}

/// Whether `recorded` (the `InprocServer32` default value, possibly quoted) names exactly the
/// compiled-in DLL `compiled`, compared case-insensitively and without surrounding whitespace or
/// quotes. Empty values and anything else fail closed.
#[must_use]
pub fn inproc_matches_compiled(recorded: &str, compiled: &std::path::Path) -> bool {
    let recorded = recorded.trim().trim_matches('"').trim();
    if recorded.is_empty() {
        return false;
    }
    let compiled = compiled.to_string_lossy();
    recorded.eq_ignore_ascii_case(compiled.trim().trim_matches('"'))
}

/// Whether the DLL at `path` exists, is a PE image and its machine is x64 (`AMD64`); any error
/// fails closed.
#[must_use]
pub fn dll_is_native_x64(path: &std::path::Path) -> bool {
    path.is_file() && pe_machine_of_file(path) == Some(PE_MACHINE_AMD64)
}

/// Decode and sanitise a control blob from untrusted bytes. Allocation-free, panic-free, no
/// `unsafe`. `None` means **disengaged** (wrong type/size, other major, bad length, malformed
/// body); a stale or future lease is returned with `budget_frames = 0` and `engaged` cleared by
/// [`ApoControlBlob::published_at`], never kept alive.
#[must_use]
pub fn decode_apo_blob(bytes: &[u8]) -> Option<ApoControlBlob> {
    if bytes.len() < APO_BLOB_HEADER_LEN || bytes.len() > APO_BLOB_MAX_LEN {
        return None;
    }
    if bytes[0..4] != APO_BLOB_MAGIC {
        return None;
    }
    let major = u16::from_le_bytes([bytes[4], bytes[5]]);
    if major != APO_BLOB_MAJOR {
        return None;
    }
    let minor = u16::from_le_bytes([bytes[6], bytes[7]]);
    let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if length < APO_BLOB_BODY_LEN_V1_0 {
        return None;
    }
    if bytes.len().checked_sub(APO_BLOB_HEADER_LEN)? != length {
        return None;
    }
    let body = bytes.get(APO_BLOB_HEADER_LEN..)?;
    let mut cursor = 0_usize;
    let take = |cursor: &mut usize, n: usize| -> Option<&[u8]> {
        let end = cursor.checked_add(n)?;
        let slice = body.get(*cursor..end)?;
        *cursor = end;
        Some(slice)
    };
    let engaged = *take(&mut cursor, 1)?.first()? != 0;
    let generation = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().ok()?);
    let renewed_at = u64::from_le_bytes(take(&mut cursor, 8)?.try_into().ok()?);
    let raw_lease = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().ok()?);
    let lease_ms = if raw_lease == 0 || !valid_lease_ms(raw_lease) {
        0
    } else {
        raw_lease
    };
    let reset_filter_seq = u64::from_le_bytes(take(&mut cursor, 8)?.try_into().ok()?);
    let mut events = [0_u32; APO_EVENT_SLOTS];
    for slot in &mut events {
        *slot = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().ok()?);
    }
    let power = *take(&mut cursor, 1)?.first()? != 0;
    let mute = *take(&mut cursor, 1)?.first()? != 0;
    let eq_on = *take(&mut cursor, 1)?.first()? != 0;
    let num_bands = *take(&mut cursor, 1)?.first()?;
    let compat = *take(&mut cursor, 1)?.first()?;
    let reverb_tag = *take(&mut cursor, 1)?.first()?;
    let reverb_strength = *take(&mut cursor, 1)?.first()?;

    let read_f32 = |cursor: &mut usize| -> Option<f32> {
        Some(f32::from_le_bytes(take(cursor, 4)?.try_into().ok()?))
    };
    let mut effects = [0.0_f32; Effect::COUNT];
    for slot in &mut effects {
        *slot = read_f32(&mut cursor)?;
    }
    let mut band_center_hz = [0.0_f32; eq::MAX_BANDS];
    for slot in &mut band_center_hz {
        *slot = read_f32(&mut cursor)?;
    }
    let mut band_boost_db = [0.0_f32; eq::MAX_BANDS];
    for slot in &mut band_boost_db {
        *slot = read_f32(&mut cursor)?;
    }
    let filter_q = read_f32(&mut cursor)?;
    let master_gain_db = read_f32(&mut cursor)?;
    let balance = read_f32(&mut cursor)?;
    let volume_leveling_db = read_f32(&mut cursor)?;
    if cursor != APO_BLOB_BODY_LEN_V1_0 {
        return None;
    }

    let mode_reverb = match reverb_tag {
        1 => ModeReverb::Hall {
            strength: reverb_strength,
        },
        2 if minor >= APO_BLOB_MINOR_V1_1 => {
            // The v1.1 reverb extension follows the frozen v1.0 body. A truncated extension is a
            // malformed body (disengaged); a higher minor's fields beyond it are ignored.
            let ext = body.get(APO_BLOB_BODY_LEN_V1_0..APO_BLOB_BODY_LEN_V1_1)?;
            let algorithm = crate::reverb::ReverbAlgorithm::from_u8(ext[0]);
            let mut cursor = 4_usize;
            let mut read_ext = || -> Option<f32> {
                let end = cursor.checked_add(4)?;
                let bytes: [u8; 4] = ext.get(cursor..end)?.try_into().ok()?;
                cursor = end;
                Some(f32::from_le_bytes(bytes))
            };
            ModeReverb::Custom(crate::reverb::ReverbDspParams {
                algorithm,
                strength: reverb_strength,
                rt60_s: read_ext()?,
                pre_delay_ms: read_ext()?,
                wet_db: read_ext()?,
                damping_hz: read_ext()?,
                hp_hz: read_ext()?,
                lp_hz: read_ext()?,
                stereo_width: read_ext()?,
            })
        }
        // A v1.0 reader (minor 0) knows no custom reverb tag, and every unknown tag of any minor
        // is safely Off.
        _ => ModeReverb::Off,
    };
    let mut params = DspParams {
        power,
        mute,
        eq_on,
        num_bands,
        compat: if compat == 1 {
            crate::messages::DspCompat::Windows
        } else {
            crate::messages::DspCompat::Linux
        },
        band_center_hz,
        band_boost_db,
        filter_q,
        master_gain_db,
        balance,
        volume_leveling_db,
        effects,
        mode_reverb,
    };
    params.sanitise();
    let stages = if minor >= APO_BLOB_MINOR_V1_2 {
        // A body too short for the extension keeps the presets and plays none of the rest.
        body.get(APO_BLOB_BODY_LEN_V1_1..)
            .and_then(|ext| ApoStages::decode(ext, minor))
            .unwrap_or_default()
    } else {
        ApoStages::default()
    };

    Some(ApoControlBlob {
        engaged,
        generation,
        renewed_at,
        lease_ms,
        reset_filter_seq,
        events,
        params,
        stages,
        minor,
        budget_frames: 0,
    })
}

// -------------------------------------------------------------------------------------------------
// Heartbeat (Volatile store, PID 3)
// -------------------------------------------------------------------------------------------------

/// Magic of the heartbeat in the CAPX `Volatile` store.
pub const APO_HEARTBEAT_MAGIC: [u8; 4] = *b"CFXK";
/// Schema version of the heartbeat.
pub const APO_HEARTBEAT_SCHEMA: u32 = 1;
/// Encoded heartbeat length of v1.0 (80 bytes; the layout is frozen in
/// [`encode_apo_heartbeat`]).
pub const APO_HEARTBEAT_LEN: usize = 80;

/// Processing state reported by the effect, the load evidence of rev 4 R4-D39.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum ApoAckState {
    /// Bit-exact delayed pass-through (disengaged, no blob, process end of a CHAIN reverb tail).
    #[default]
    PassThrough = 0,
    /// Processing through `crossfx_dsp::Engine`.
    Processing = 1,
    /// Locked format outside the supported scope (16–192 kHz, 2–8 channels).
    UnsupportedFormat = 2,
    /// Allocation failed inside `audiodg`: the lock is accepted pass-through.
    OutOfMemory = 3,
    /// A devnode classified as FxSound's driver (§4.1): pass-through for the object's life.
    FxSoundEndpoint = 4,
    /// A blob is present but stale/future/unknown; pass-through until a valid one arrives.
    Disengaged = 5,
    /// The capture object's reference stream arrived at another rate or channel count: the
    /// canceller stays off and the delayed pass-through carries the lock.
    ReferenceFormat = 6,
}

impl ApoAckState {
    /// Decode a raw `u32`, total: an unknown value reads as [`Self::PassThrough`].
    #[must_use]
    pub const fn from_u32(raw: u32) -> Self {
        match raw {
            1 => Self::Processing,
            2 => Self::UnsupportedFormat,
            3 => Self::OutOfMemory,
            4 => Self::FxSoundEndpoint,
            5 => Self::Disengaged,
            6 => Self::ReferenceFormat,
            _ => Self::PassThrough,
        }
    }

    /// Whether the render effect is loaded and passes the sound through on purpose, until Windows
    /// sets it up anew: a format outside its scope, no memory, or an FxSound endpoint.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::UnsupportedFormat | Self::OutOfMemory | Self::FxSoundEndpoint
        )
    }
}

/// Heartbeat written non-RT into the endpoint's CAPX `Volatile` store and read by CrossFX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApoHeartbeat {
    /// Host process id (`audiodg.exe` or a test harness).
    pub pid: u32,
    /// Counter bumped at each `LockForProcess`.
    pub lock_serial: u32,
    /// Processing mode of the instance (`0` = DEFAULT; every other mode passes through).
    pub mode: u32,
    /// Last blob generation the effect published (0 = none).
    pub applied_generation: u32,
    /// Major version of the last blob the effect decoded (0 before any).
    pub applied_major: u16,
    /// Minor version of the last blob the effect decoded (0 before any).
    pub applied_minor: u16,
    /// What the effect is doing now.
    pub state: ApoAckState,
    /// Locked sample rate in Hz (0 when unlocked).
    pub sample_rate: u32,
    /// Locked channel count (0 when unlocked).
    pub channels: u32,
    /// Cumulative frames seen by `APOProcess` since the object was created, pass-through included:
    /// the monotonic load evidence.
    pub frames_total: u64,
    /// Frames processed by the DSP path, zeroed by event slot 2 (`ResetProcessedTime`).
    pub processed_frames: u64,
    /// UTC `FILETIME` when this heartbeat was written.
    pub written_at: u64,
    /// Frames left in the RT lease budget at the last publication.
    pub budget_left_frames: u64,
    /// The highest blob minor this build of the effect applies ([`APO_BLOB_KNOWN_MINOR`]), whatever
    /// it was last given: how the engine tells an effect Windows still holds from before an update.
    /// 0 from an effect older than 1.3.0, which left these bytes zero.
    pub known_minor: u16,
    /// The locked format's speaker mask (`WAVEFORMATEXTENSIBLE::dwChannelMask`); 0 when it named
    /// none, and from an effect older than 1.3.0.
    pub channel_mask: u32,
}

/// Live APO status as the engine reports it ([`crate::messages::AudioToUi::ApoStatus`]; rev 4
/// R4-D39/D42): the effect's latest heartbeat, whether it is fresh and Processing (the load
/// evidence), whether CrossFX has it engaged, the endpoint it targets and the engine's negative
/// load verdict. `heartbeat.frames_total` and `heartbeat.processed_frames` move as audio flows;
/// consumers that watch for changes compare the other fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApoStatusSnapshot {
    /// The latest heartbeat read from the target's CAPX `Volatile` store, if any.
    pub heartbeat: Option<ApoHeartbeat>,
    /// The heartbeat is fresh: `written_at != 0`, `now >= written_at`, and at most 5 s old, with
    /// a non-zero pid.
    pub fresh: bool,
    /// Load evidence: fresh, DEFAULT mode (`mode == 0`), `state == Processing`.
    pub processing: bool,
    /// CrossFX has written an engaged blob to the target (and not yet disengaged it).
    pub engaged: bool,
    /// The real hardware render endpoint CrossFX targets, if any.
    pub target: Option<String>,
    /// The engine's negative load verdict (watchdog or broken registration).
    pub load_failed: bool,
    /// The generation of the latest **non-renewal** blob the effect's heartbeat has acknowledged
    /// (engage, parameter change, event or disengage; 0 before any): lease renewals bump the
    /// writer's and heartbeat's `applied_generation` without changing this, so consumers that
    /// must react to real applied changes can tell them from the 2 s renewal. Not part of the
    /// heartbeat wire or status JSON (the JSON keeps the heartbeat fields 1:1).
    pub applied_change_generation: u32,
}

/// The engine's live microphone (capture APO) status as the app reports it in `--status --json`
/// (`apo.microphone`), `--watch` and the selector (plan §3.2, design rev 4 §7.8).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApoMicrophoneSnapshot {
    /// `cable`, `apo` or `none`.
    pub path: String,
    /// The selected microphone's endpoint id when the path is `apo`.
    pub endpoint: Option<String>,
    /// State code (`engaged`, `disengaged`, `not_set_up`, `not_registered`, `restart_pending`,
    /// `not_loaded`, or an endpoint reason such as `vendor_effects`, `ineligible`,
    /// `enhancements_off`, `effect_pack`, `device_format`, `unsupported_format`,
    /// `out_of_memory`, `reference_format`).
    pub state: String,
    /// The echo reference endpoint's friendly name when the heartbeat names it.
    pub reference: Option<String>,
    /// Presence verdict: `unknown`, `absent`, `removed` or `heard`.
    pub echo: Option<String>,
    /// Whether the presence test holds the makeup cap.
    pub cap_held: Option<bool>,
    /// Reference packets accepted.
    pub reference_packets: Option<u64>,
    /// Whether the selected microphone supports RAW processing.
    pub raw_supported: Option<bool>,
    /// Whether the effect is on the microphone and Windows is told to give it the RAW streams too,
    /// so that an application which opens one may well get it processed.
    pub raw_processed: bool,
    /// The latest capture heartbeat read from the `Volatile` store.
    pub heartbeat: Option<ApoCaptureHeartbeat>,
    /// Whether the heartbeat is fresh (not in the future, at most 5 s old, non-zero pid).
    pub fresh: bool,
    /// CrossFX wrote an engaged capture blob to the target.
    pub engaged: bool,
    /// Load evidence: fresh, processing mode, state `Processing`.
    pub processing: bool,
    /// The engine's negative load verdict (watchdog or broken registration, path U).
    pub load_failed: bool,
    /// Why the microphone is not processed (`needs_cable`, `input_off`, `mic_apo_none`,
    /// `windows_10`, `pc_sound_in_mic`, or an endpoint reason).
    pub reason: Option<String>,
    /// PC-sound-in-mic is on while the capture APO path has no lane mixing point.
    pub pc_sound_in_mic_blocked: bool,
    /// Where the live meters come from while they are looked at, or read by a `--watch --meters`
    /// stream.
    pub meters: CaptureMetersState,
    /// How the effect's echo reference meets the microphone, as the latest meters say.
    pub alignment: Option<CaptureAlignment>,
    /// Every connected microphone and what stands in the effect's way on it, the selected one
    /// among them.
    pub microphones: Vec<crate::microphone_fit::MicrophoneFit>,
}

/// The live meters of the capture APO, as the engine has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CaptureMetersState {
    /// Nobody looks at them, or the effect does not process.
    #[default]
    Off,
    /// Asked for, and none has come yet.
    Waiting,
    /// They come from another program's recording.
    Live,
    /// Nobody records, so CrossFX itself keeps the microphone open for them: Windows shows its
    /// microphone icon.
    Listening,
    /// The effect that Windows has loaded is of a version that writes none.
    OldEffect,
    /// A program had the microphone open before CrossFX's processing was switched on. The effect
    /// passes its sound on as it is until every program has closed the microphone.
    HeldBefore,
    /// Nobody records, and Windows' privacy setting keeps CrossFX from the microphone.
    Denied,
    /// Another program holds the microphone in exclusive mode, which leaves the effect out.
    InUse,
    /// Nobody records, and the microphone could not be opened.
    NoMicrophone,
    /// CrossFX had the microphone open, and the effect gave no meters.
    NoAnswer,
}

impl CaptureMetersState {
    /// Stable status spelling.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Waiting => "waiting",
            Self::Live => "live",
            Self::Listening => "listening",
            Self::OldEffect => "old_effect",
            Self::HeldBefore => "held_before",
            Self::Denied => "denied",
            Self::InUse => "in_use",
            Self::NoMicrophone => "no_microphone",
            Self::NoAnswer => "no_answer",
        }
    }
}

/// How the packets of the echo reference and of the microphone meet in the effect: what a report
/// of an echo left in is judged by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureAlignment {
    /// Whether Windows' time stamps of both streams are used, rather than the time of arrival.
    pub stamps_used: bool,
    /// How long ago the newest microphone packet was recorded when it came, in µs.
    pub mic_age_us: i32,
    /// The same of the reference.
    pub reference_age_us: i32,
    /// Reference packets taken.
    pub packets: u64,
    /// Reference frames missing between two packets.
    pub gap_frames: u64,
    /// Reference frames that came too late.
    pub late_frames: u64,
    /// Reference frames dropped.
    pub dropped_frames: u64,
    /// Times the reference was aligned anew.
    pub jumps: u64,
    /// The delay between the reference and its echo that the canceller works with, in ms: the one
    /// it found, or before that the one it started from, and nothing here says which. `None` while
    /// echo cancellation is off or has no canceller, and from an effect before 1.3.1.
    pub delay_ms: Option<u32>,
}

/// The calibration wizard's capture-hold acknowledgement states (plan 3.2, P6 bound).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureApoHoldOutcome {
    /// The disengaged blob was written; waiting for the acknowledgement.
    Pending,
    /// A fresh non-processing acknowledgement with a new lock counter arrived.
    Confirmed,
    /// Timeout while the effect still answered `Processing` with the old lock counter (another
    /// program holds the microphone graph): the wizard reports "another program is using the
    /// microphone".
    MicrophoneInUse,
    /// No fresh acknowledgement with a new lock counter arrived within the bound.
    CouldNotConfirm,
    /// The hold was released and the capture blob is free to engage again.
    Released,
}

/// Encode a heartbeat into its fixed 80-byte v1.0 layout:
/// magic (4), schema (4), pid (4), lock_serial (4), mode (4), applied_generation (4),
/// applied_major (2), applied_minor (2), state (4), sample_rate (4), channels (4),
/// known_minor (2), reserved (2), frames_total (8), processed_frames (8), written_at (8),
/// budget_left_frames (8), channel_mask (4). Little-endian. `known_minor` and `channel_mask` were
/// reserved and zero before 1.3.0, and an older CrossFX does not look at them: the schema stays 1.
#[must_use]
pub fn encode_apo_heartbeat(hb: &ApoHeartbeat) -> [u8; APO_HEARTBEAT_LEN] {
    let mut out = [0_u8; APO_HEARTBEAT_LEN];
    out[0..4].copy_from_slice(&APO_HEARTBEAT_MAGIC);
    out[4..8].copy_from_slice(&APO_HEARTBEAT_SCHEMA.to_le_bytes());
    out[8..12].copy_from_slice(&hb.pid.to_le_bytes());
    out[12..16].copy_from_slice(&hb.lock_serial.to_le_bytes());
    out[16..20].copy_from_slice(&hb.mode.to_le_bytes());
    out[20..24].copy_from_slice(&hb.applied_generation.to_le_bytes());
    out[24..26].copy_from_slice(&hb.applied_major.to_le_bytes());
    out[26..28].copy_from_slice(&hb.applied_minor.to_le_bytes());
    out[28..32].copy_from_slice(&(hb.state as u32).to_le_bytes());
    out[32..36].copy_from_slice(&hb.sample_rate.to_le_bytes());
    out[36..40].copy_from_slice(&hb.channels.to_le_bytes());
    out[40..42].copy_from_slice(&hb.known_minor.to_le_bytes());
    // 42..44 reserved, zero.
    out[44..52].copy_from_slice(&hb.frames_total.to_le_bytes());
    out[52..60].copy_from_slice(&hb.processed_frames.to_le_bytes());
    out[60..68].copy_from_slice(&hb.written_at.to_le_bytes());
    out[68..76].copy_from_slice(&hb.budget_left_frames.to_le_bytes());
    out[76..80].copy_from_slice(&hb.channel_mask.to_le_bytes());
    out
}

/// Decode a heartbeat from untrusted bytes; wrong length, magic or schema gives `None`.
#[must_use]
pub fn decode_apo_heartbeat(bytes: &[u8]) -> Option<ApoHeartbeat> {
    if bytes.len() != APO_HEARTBEAT_LEN || bytes[0..4] != APO_HEARTBEAT_MAGIC {
        return None;
    }
    let schema = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if schema != APO_HEARTBEAT_SCHEMA {
        return None;
    }
    Some(ApoHeartbeat {
        pid: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
        lock_serial: u32::from_le_bytes(bytes[12..16].try_into().ok()?),
        mode: u32::from_le_bytes(bytes[16..20].try_into().ok()?),
        applied_generation: u32::from_le_bytes(bytes[20..24].try_into().ok()?),
        applied_major: u16::from_le_bytes(bytes[24..26].try_into().ok()?),
        applied_minor: u16::from_le_bytes(bytes[26..28].try_into().ok()?),
        state: ApoAckState::from_u32(u32::from_le_bytes(bytes[28..32].try_into().ok()?)),
        sample_rate: u32::from_le_bytes(bytes[32..36].try_into().ok()?),
        channels: u32::from_le_bytes(bytes[36..40].try_into().ok()?),
        frames_total: u64::from_le_bytes(bytes[44..52].try_into().ok()?),
        processed_frames: u64::from_le_bytes(bytes[52..60].try_into().ok()?),
        written_at: u64::from_le_bytes(bytes[60..68].try_into().ok()?),
        budget_left_frames: u64::from_le_bytes(bytes[68..76].try_into().ok()?),
        known_minor: u16::from_le_bytes(bytes[40..42].try_into().ok()?),
        channel_mask: u32::from_le_bytes(bytes[76..80].try_into().ok()?),
    })
}

// -------------------------------------------------------------------------------------------------
// The capture control blob (User store, capture FMTID / PID 2)
// -------------------------------------------------------------------------------------------------

/// Container magic of the capture control blob (plan O1: `CFXC`, because render meters already use
/// `CFXM`).
pub const APO_CAPTURE_BLOB_MAGIC: [u8; 4] = *b"CFXC";
/// Major version understood by this build (different major: disengaged).
pub const APO_CAPTURE_BLOB_MAJOR: u16 = 1;
/// Minor version this build writes.
pub const APO_CAPTURE_BLOB_MINOR: u16 = 0;
/// Highest capture-blob minor whose fields this build decodes and applies.
pub const APO_CAPTURE_BLOB_KNOWN_MINOR: u16 = 1;
/// The minor of a blob that asks for the live meters: v1.0's body and four bytes after it, the
/// first of them flags (bit 0: the meters are wanted; bit 1, which an effect of 1.3 leaves
/// unread: the user hears the PC in headphones), which an effect of 1.2 leaves unread. A blob with
/// neither is written as v1.0, byte for byte as 1.2 wrote it.
pub const APO_CAPTURE_BLOB_MINOR_METERS: u16 = 1;
/// Body bytes of capture blob v1.1.
pub const APO_CAPTURE_BLOB_BODY_LEN_V1_1: usize = APO_CAPTURE_BLOB_BODY_LEN_V1_0 + 4;
/// Body bytes of capture blob v1.0: lease/engagement/echo_cancel (18) + the `InputDspParams`
/// wire table (356).
pub const APO_CAPTURE_BLOB_BODY_LEN_V1_0: usize = 374;

/// The capture control blob as the engine writes it and as the capture object decodes it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ApoCaptureBlob {
    /// Whether CrossFX asks for processing. `false` = bit-exact delayed pass-through.
    pub engaged: bool,
    /// Bumped by the writer on every write, renewals included.
    pub generation: u32,
    /// UTC `FILETIME` of the last renewal; 0 = invalid/stale.
    pub renewed_at: u64,
    /// Lease length in ms (only 2 000–30 000 is valid; 0 or anything else is stale).
    pub lease_ms: u32,
    /// Whether the canceller runs in front of the voice chain (`false` = voice chain only).
    pub echo_cancel: bool,
    /// The voice-chain snapshot.
    pub params: InputDspParams,
    /// Header minor version this blob was encoded with / decoded from.
    pub minor: u16,
    /// Whether the effect writes its live meters ([`ApoCaptureMeters`]): only while somebody
    /// looks at them.
    pub meters: bool,
    /// Whether the canceller counts on headphones ([`crate::EchoListening`]): read when the
    /// effect builds its canceller, at a lock.
    pub headphones: bool,
    /// Non-RT computed frames left under the lease; never encoded.
    pub budget_frames: u64,
}

impl ApoCaptureBlob {
    /// Whether the lease is valid at `now_filetime` (same rules as the render blob).
    #[must_use]
    pub fn lease_active(&self, now_filetime: u64) -> bool {
        if self.renewed_at == 0 || !valid_lease_ms(self.lease_ms) {
            return false;
        }
        let Some(elapsed) = now_filetime.checked_sub(self.renewed_at) else {
            return false;
        };
        let lease_ticks = u64::from(self.lease_ms).saturating_mul(10_000);
        elapsed <= lease_ticks
    }

    /// Whether the capture effect may engage: `engaged`, `params.power` (an `engaged` blob with
    /// `power == false` is treated as disengaged) and a valid lease.
    #[must_use]
    pub fn effective_engaged(&self, now_filetime: u64) -> bool {
        self.engaged && self.params.power && self.lease_active(now_filetime)
    }

    /// Frames the RT side may still process under the lease at `now_filetime` and `rate` Hz.
    #[must_use]
    pub fn remaining_frames(&self, now_filetime: u64, rate: u32) -> u64 {
        if !self.lease_active(now_filetime) || rate == 0 {
            return 0;
        }
        let Some(elapsed) = now_filetime.checked_sub(self.renewed_at) else {
            return 0;
        };
        let lease_ticks = u64::from(self.lease_ms).saturating_mul(10_000);
        let remaining_ticks = lease_ticks.saturating_sub(elapsed);
        remaining_ticks
            .saturating_mul(u64::from(rate))
            .checked_div(10_000_000)
            .unwrap_or(0)
    }

    /// A copy made effective at `now_filetime`: stale, future or `power == false` becomes
    /// disengaged and loses its budget. Without a lease nobody looks at the meters either: a
    /// CrossFX that was killed could not take its wish back.
    #[must_use]
    pub fn published_at(&self, now_filetime: u64, rate: u32) -> Self {
        let lease = self.lease_active(now_filetime);
        let mut out = *self;
        out.engaged = self.engaged && self.params.power && lease;
        out.meters = self.meters && lease;
        out.budget_frames = if lease && self.params.power {
            self.remaining_frames(now_filetime, rate)
        } else {
            0
        };
        out
    }

    /// Charge `frames` against the frame budget.
    #[must_use]
    pub fn charge_budget(&self, frames: u64) -> Option<u64> {
        self.budget_frames.checked_sub(frames)
    }
}

#[inline]
fn read_flag(byte: u8) -> bool {
    byte != 0
}

fn denoise_level_to_u8(v: crate::DenoiseLevel) -> u8 {
    match v {
        crate::DenoiseLevel::Off => 0,
        crate::DenoiseLevel::Light => 1,
        crate::DenoiseLevel::Medium => 2,
        crate::DenoiseLevel::Strong => 3,
    }
}
fn denoise_level_from_u8(v: u8) -> crate::DenoiseLevel {
    match v {
        0 => crate::DenoiseLevel::Off,
        1 => crate::DenoiseLevel::Light,
        2 => crate::DenoiseLevel::Medium,
        3 => crate::DenoiseLevel::Strong,
        _ => crate::DenoiseLevel::default(),
    }
}
fn denoise_channels_to_u8(v: crate::DenoiseChannelMode) -> u8 {
    match v {
        crate::DenoiseChannelMode::Mono => 0,
        crate::DenoiseChannelMode::Linked => 1,
        crate::DenoiseChannelMode::Independent => 2,
    }
}
fn denoise_channels_from_u8(v: u8) -> crate::DenoiseChannelMode {
    match v {
        0 => crate::DenoiseChannelMode::Mono,
        1 => crate::DenoiseChannelMode::Linked,
        2 => crate::DenoiseChannelMode::Independent,
        _ => crate::DenoiseChannelMode::default(),
    }
}
fn dereverb_to_u8(v: crate::DereverbLevel) -> u8 {
    match v {
        crate::DereverbLevel::Off => 0,
        crate::DereverbLevel::Light => 1,
        crate::DereverbLevel::Medium => 2,
        crate::DereverbLevel::Strong => 3,
    }
}
fn dereverb_from_u8(v: u8) -> crate::DereverbLevel {
    match v {
        0 => crate::DereverbLevel::Off,
        1 => crate::DereverbLevel::Light,
        2 => crate::DereverbLevel::Medium,
        3 => crate::DereverbLevel::Strong,
        _ => crate::DereverbLevel::default(),
    }
}
fn detection_to_u8(v: crate::Detection) -> u8 {
    match v {
        crate::Detection::Peak => 0,
        crate::Detection::Rms => 1,
    }
}
fn detection_from_u8(v: u8) -> crate::Detection {
    match v {
        0 => crate::Detection::Peak,
        1 => crate::Detection::Rms,
        _ => crate::Detection::default(),
    }
}
fn deesser_mode_to_u8(v: crate::DeEsserMode) -> u8 {
    match v {
        crate::DeEsserMode::Classic => 0,
        crate::DeEsserMode::Adaptive => 1,
    }
}
fn deesser_mode_from_u8(v: u8) -> crate::DeEsserMode {
    match v {
        0 => crate::DeEsserMode::Classic,
        1 => crate::DeEsserMode::Adaptive,
        _ => crate::DeEsserMode::default(),
    }
}

/// Encode a capture control blob as v1.0 (header + [`APO_CAPTURE_BLOB_BODY_LEN_V1_0`]), or as
/// v1.1 when it asks for the meters or says headphones.
#[must_use]
pub fn encode_capture_blob(blob: &ApoCaptureBlob) -> Vec<u8> {
    let flags = u8::from(blob.meters) | u8::from(blob.headphones) << 1;
    let (minor, length) = if flags != 0 {
        let minor = blob.minor.max(APO_CAPTURE_BLOB_MINOR_METERS);
        (minor, APO_CAPTURE_BLOB_BODY_LEN_V1_1)
    } else {
        (blob.minor, APO_CAPTURE_BLOB_BODY_LEN_V1_0)
    };
    let mut out = Vec::with_capacity(APO_BLOB_HEADER_LEN + length);
    out.extend_from_slice(&APO_CAPTURE_BLOB_MAGIC);
    out.extend_from_slice(&APO_CAPTURE_BLOB_MAJOR.to_le_bytes());
    out.extend_from_slice(&minor.to_le_bytes());
    out.extend_from_slice(&(length as u32).to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    debug_assert_eq!(out.len(), APO_BLOB_HEADER_LEN);
    out.push(u8::from(blob.engaged));
    out.extend_from_slice(&blob.generation.to_le_bytes());
    out.extend_from_slice(&blob.renewed_at.to_le_bytes());
    out.extend_from_slice(&blob.lease_ms.to_le_bytes());
    out.push(u8::from(blob.echo_cancel));
    let p = &blob.params;
    out.push(u8::from(p.power));
    out.push(u8::from(p.mute));
    out.extend_from_slice(&p.highpass_hz.to_le_bytes());
    out.push(p.highpass_order);
    out.push(u8::from(p.rnnoise));
    out.push(denoise_level_to_u8(p.denoise_level));
    out.push(denoise_channels_to_u8(p.denoise_channels));
    for v in [
        p.denoise_control.max_suppression_db,
        p.denoise_control.vad_threshold,
        p.denoise_control.voice_preservation,
        p.denoise_control.wet_dry,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(dereverb_to_u8(p.dereverb));
    out.push(u8::from(p.gate_on));
    for v in [
        p.gate_threshold_db,
        p.gate_ratio,
        p.gate_range_db,
        p.gate_attack_ms,
        p.gate_release_ms,
        p.gate_hold_ms,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(detection_to_u8(p.gate_detection));
    out.push(u8::from(p.vad_gate));
    out.push(u8::from(p.eq_on));
    out.push(p.num_bands);
    for &v in &p.band_center_hz {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for &v in &p.band_boost_db {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&p.filter_q.to_le_bytes());
    out.push(u8::from(p.deesser_on));
    out.extend_from_slice(&p.deesser_hz.to_le_bytes());
    out.extend_from_slice(&p.deesser_threshold_db.to_le_bytes());
    out.push(deesser_mode_to_u8(p.deesser_mode));
    out.push(u8::from(p.compressor_on));
    for v in [
        p.compressor_threshold_db,
        p.compressor_ratio,
        p.compressor_knee_db,
        p.compressor_attack_ms,
        p.compressor_release_ms,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(detection_to_u8(p.compressor_detection));
    out.extend_from_slice(&p.makeup_db.to_le_bytes());
    out.extend_from_slice(&p.ceiling_db.to_le_bytes());
    debug_assert_eq!(
        out.len(),
        APO_BLOB_HEADER_LEN + APO_CAPTURE_BLOB_BODY_LEN_V1_0
    );
    if flags != 0 {
        out.extend_from_slice(&[flags, 0, 0, 0]);
    }
    out
}

/// Decode and sanitise a capture control blob from untrusted bytes. Allocation-free, panic-free,
/// no `unsafe`. `None` means disengaged (wrong type/size, other major, bad length, malformed
/// body); a stale/future lease is cleared by [`ApoCaptureBlob::published_at`].
#[must_use]
pub fn decode_capture_blob(bytes: &[u8]) -> Option<ApoCaptureBlob> {
    if bytes.len() < APO_BLOB_HEADER_LEN || bytes.len() > APO_BLOB_MAX_LEN {
        return None;
    }
    if bytes[0..4] != APO_CAPTURE_BLOB_MAGIC {
        return None;
    }
    let major = u16::from_le_bytes([bytes[4], bytes[5]]);
    if major != APO_CAPTURE_BLOB_MAJOR {
        return None;
    }
    let minor = u16::from_le_bytes([bytes[6], bytes[7]]);
    let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if length < APO_CAPTURE_BLOB_BODY_LEN_V1_0 {
        return None;
    }
    if bytes.len().checked_sub(APO_BLOB_HEADER_LEN)? < length {
        return None;
    }
    let body = bytes.get(APO_BLOB_HEADER_LEN..APO_BLOB_HEADER_LEN + length)?;
    let mut cursor = 0_usize;
    let take = |cursor: &mut usize, n: usize| -> Option<&[u8]> {
        let end = cursor.checked_add(n)?;
        let slice = body.get(*cursor..end)?;
        *cursor = end;
        Some(slice)
    };
    let engaged = read_flag(*take(&mut cursor, 1)?.first()?);
    let generation = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().ok()?);
    let renewed_at = u64::from_le_bytes(take(&mut cursor, 8)?.try_into().ok()?);
    let raw_lease = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().ok()?);
    let lease_ms = if raw_lease == 0 || !valid_lease_ms(raw_lease) {
        0
    } else {
        raw_lease
    };
    let echo_cancel = read_flag(*take(&mut cursor, 1)?.first()?);
    let flag = |cursor: &mut usize| -> Option<bool> { Some(read_flag(*take(cursor, 1)?.first()?)) };
    let read_f32 = |cursor: &mut usize| -> Option<f32> {
        Some(f32::from_le_bytes(take(cursor, 4)?.try_into().ok()?))
    };
    let power = flag(&mut cursor)?;
    let mute = flag(&mut cursor)?;
    let highpass_hz = read_f32(&mut cursor)?;
    let highpass_order = *take(&mut cursor, 1)?.first()?;
    let rnnoise = flag(&mut cursor)?;
    let denoise_level = denoise_level_from_u8(*take(&mut cursor, 1)?.first()?);
    let denoise_channels = denoise_channels_from_u8(*take(&mut cursor, 1)?.first()?);
    let denoise_control = crate::DenoiseControl {
        max_suppression_db: read_f32(&mut cursor)?,
        vad_threshold: read_f32(&mut cursor)?,
        voice_preservation: read_f32(&mut cursor)?,
        wet_dry: read_f32(&mut cursor)?,
    };
    let dereverb = dereverb_from_u8(*take(&mut cursor, 1)?.first()?);
    let gate_on = flag(&mut cursor)?;
    let gate_threshold_db = read_f32(&mut cursor)?;
    let gate_ratio = read_f32(&mut cursor)?;
    let gate_range_db = read_f32(&mut cursor)?;
    let gate_attack_ms = read_f32(&mut cursor)?;
    let gate_release_ms = read_f32(&mut cursor)?;
    let gate_hold_ms = read_f32(&mut cursor)?;
    let gate_detection = detection_from_u8(*take(&mut cursor, 1)?.first()?);
    let vad_gate = flag(&mut cursor)?;
    let eq_on = flag(&mut cursor)?;
    let num_bands = *take(&mut cursor, 1)?.first()?;
    let mut band_center_hz = [0.0_f32; eq::MAX_BANDS];
    for slot in &mut band_center_hz {
        *slot = read_f32(&mut cursor)?;
    }
    let mut band_boost_db = [0.0_f32; eq::MAX_BANDS];
    for slot in &mut band_boost_db {
        *slot = read_f32(&mut cursor)?;
    }
    let filter_q = read_f32(&mut cursor)?;
    let deesser_on = flag(&mut cursor)?;
    let deesser_hz = read_f32(&mut cursor)?;
    let deesser_threshold_db = read_f32(&mut cursor)?;
    let deesser_mode = deesser_mode_from_u8(*take(&mut cursor, 1)?.first()?);
    let compressor_on = flag(&mut cursor)?;
    let compressor_threshold_db = read_f32(&mut cursor)?;
    let compressor_ratio = read_f32(&mut cursor)?;
    let compressor_knee_db = read_f32(&mut cursor)?;
    let compressor_attack_ms = read_f32(&mut cursor)?;
    let compressor_release_ms = read_f32(&mut cursor)?;
    let compressor_detection = detection_from_u8(*take(&mut cursor, 1)?.first()?);
    let makeup_db = read_f32(&mut cursor)?;
    let ceiling_db = read_f32(&mut cursor)?;
    if cursor != APO_CAPTURE_BLOB_BODY_LEN_V1_0 {
        return None;
    }
    let flags =
        if minor >= APO_CAPTURE_BLOB_MINOR_METERS && length >= APO_CAPTURE_BLOB_BODY_LEN_V1_1 {
            body.get(cursor).copied().unwrap_or(0)
        } else {
            0
        };
    let mut params = InputDspParams {
        power,
        mute,
        highpass_hz,
        highpass_order,
        rnnoise,
        denoise_level,
        denoise_channels,
        denoise_control,
        dereverb,
        gate_on,
        gate_threshold_db,
        gate_ratio,
        gate_range_db,
        gate_attack_ms,
        gate_release_ms,
        gate_hold_ms,
        gate_detection,
        vad_gate,
        eq_on,
        num_bands,
        band_center_hz,
        band_boost_db,
        filter_q,
        deesser_on,
        deesser_hz,
        deesser_threshold_db,
        deesser_mode,
        compressor_on,
        compressor_threshold_db,
        compressor_ratio,
        compressor_knee_db,
        compressor_attack_ms,
        compressor_release_ms,
        compressor_detection,
        makeup_db,
        ceiling_db,
    };
    params.sanitise();
    Some(ApoCaptureBlob {
        engaged,
        generation,
        renewed_at,
        lease_ms,
        echo_cancel,
        params,
        minor,
        meters: flags & 1 != 0,
        headphones: flags & 2 != 0,
        budget_frames: 0,
    })
}

// -------------------------------------------------------------------------------------------------
// Capture heartbeat (Volatile store, capture FMTID / PID 3) — magic "CFXJ"
// -------------------------------------------------------------------------------------------------

/// Magic of the capture heartbeat in the endpoint's `Volatile` store.
pub const APO_CAPTURE_HEARTBEAT_MAGIC: [u8; 4] = *b"CFXJ";
/// Schema version of the capture heartbeat.
pub const APO_CAPTURE_HEARTBEAT_SCHEMA: u32 = 1;
/// Maximum UTF-16 code units in the reference endpoint id field.
pub const APO_CAPTURE_REFERENCE_ID_MAX: usize = 260;
/// Fixed encoded capture heartbeat length (620 bytes).
pub const APO_CAPTURE_HEARTBEAT_LEN: usize = 620;
/// Maximum age of a fresh heartbeat, in 100 ns FILETIME ticks (5 s).
pub const APO_HEARTBEAT_MAX_AGE_TICKS: u64 = 50_000_000;

/// The presence test's echo verdict carried by the capture heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[repr(u32)]
pub enum EchoVerdict {
    /// No verdict yet.
    #[default]
    Unknown = 0,
    /// Judged seconds heard no echo.
    Absent = 1,
    /// The echo the canceller heard is removed.
    Removed = 2,
    /// An echo is heard and left in.
    Heard = 3,
}

impl EchoVerdict {
    /// Decode a raw `u32`, total (unknown → [`Self::Unknown`]).
    #[must_use]
    pub const fn from_u32(raw: u32) -> Self {
        match raw {
            1 => Self::Absent,
            2 => Self::Removed,
            3 => Self::Heard,
            _ => Self::Unknown,
        }
    }

    /// Stable status spelling.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Absent => "absent",
            Self::Removed => "removed",
            Self::Heard => "heard",
        }
    }
}

/// Heartbeat written non-RT by the capture object to the endpoint's `Volatile` store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApoCaptureHeartbeat {
    /// Host process id (`audiodg.exe` or the test harness).
    pub pid: u32,
    /// Counter bumped at each `LockForProcess`.
    pub lock_serial: u32,
    /// Processing mode code of the instance (`0` = DEFAULT, `1` = COMMUNICATIONS, `3` = RAW,
    /// other = other).
    pub mode: u32,
    /// Last blob generation the effect published.
    pub applied_generation: u32,
    /// Major version of the last blob decoded.
    pub applied_major: u16,
    /// Minor version of the last blob decoded (highest known).
    pub applied_minor: u16,
    /// What the effect is doing now.
    pub state: ApoAckState,
    /// Locked sample rate in Hz.
    pub sample_rate: u32,
    /// Locked channel count.
    pub channels: u32,
    /// Whether the canceller is on (`echo_cancel` of the applied blob).
    pub echo_cancel: bool,
    /// Whether the presence test holds the makeup cap.
    pub cap_held: bool,
    /// The presence verdict.
    pub echo_verdict: EchoVerdict,
    /// UTF-16 length of [`Self::reference_id`] (at most 260).
    pub reference_len: u16,
    /// Reference endpoint id (UTF-16, no terminator) from the AEC init data.
    pub reference_id: [u16; APO_CAPTURE_REFERENCE_ID_MAX],
    /// Reference stream's rate in Hz (0 when none arrived).
    pub ref_rate: u32,
    /// Reference stream's channel count.
    pub ref_channels: u32,
    /// Reference packets accepted.
    pub ref_packets: u64,
    /// Cumulative microphone frames seen by `APOProcess` (pass-through included).
    pub frames_total: u64,
    /// Microphone frames processed by the DSP path.
    pub processed_frames: u64,
    /// UTC `FILETIME` when this heartbeat was written.
    pub written_at: u64,
    /// Frames left in the RT lease budget at the last publication.
    pub budget_left_frames: u64,
}

impl Default for ApoCaptureHeartbeat {
    fn default() -> Self {
        Self {
            pid: 0,
            lock_serial: 0,
            mode: 0,
            applied_generation: 0,
            applied_major: 0,
            applied_minor: 0,
            state: ApoAckState::PassThrough,
            sample_rate: 0,
            channels: 0,
            echo_cancel: false,
            cap_held: false,
            echo_verdict: EchoVerdict::Unknown,
            reference_len: 0,
            reference_id: [0; APO_CAPTURE_REFERENCE_ID_MAX],
            ref_rate: 0,
            ref_channels: 0,
            ref_packets: 0,
            frames_total: 0,
            processed_frames: 0,
            written_at: 0,
            budget_left_frames: 0,
        }
    }
}

impl ApoCaptureHeartbeat {
    /// The reference id's UTF-16 code units (clamped to the field length).
    #[must_use]
    pub fn reference_id_units(&self) -> &[u16] {
        let len = usize::from(self.reference_len).min(APO_CAPTURE_REFERENCE_ID_MAX);
        &self.reference_id[..len]
    }

    /// The reference id as lossy UTF-16 text (non-RT callers only; allocates).
    #[must_use]
    pub fn reference_id_text(&self) -> String {
        String::from_utf16_lossy(self.reference_id_units())
    }

    /// Copy `text` into the fixed reference-id field (truncating to 260 code units).
    pub fn set_reference_id(&mut self, text: &str) {
        let mut len = 0_usize;
        for unit in text.encode_utf16().take(APO_CAPTURE_REFERENCE_ID_MAX) {
            self.reference_id[len] = unit;
            len += 1;
        }
        self.reference_len = len as u16;
    }

    /// Freshness rule (same as the render heartbeat): `written_at != 0`, `now >= written_at`,
    /// age ≤ 5 s and a non-zero pid.
    #[must_use]
    pub fn fresh_at(&self, now_filetime: u64) -> bool {
        if self.written_at == 0 || self.pid == 0 {
            return false;
        }
        match now_filetime.checked_sub(self.written_at) {
            Some(age) => age <= APO_HEARTBEAT_MAX_AGE_TICKS,
            None => false,
        }
    }

    /// Whether the voice chain runs: `Processing`, or `ReferenceFormat`, which since 1.3.0 costs
    /// the echo cancelling only. The effect of 1.2 passed the microphone through in that state;
    /// its count of processed frames stays at zero and tells the two apart.
    #[must_use]
    pub fn chain_runs(&self) -> bool {
        match self.state {
            ApoAckState::Processing => true,
            ApoAckState::ReferenceFormat => self.processed_frames > 0,
            _ => false,
        }
    }

    /// Load evidence for the build's processing mode code (`0` DEFAULT, `1` COMMUNICATIONS for
    /// the communications-only gate outcome): fresh, that mode, and the voice chain runs.
    #[must_use]
    pub fn processing_at_mode(&self, now_filetime: u64, mode: u32) -> bool {
        self.fresh_at(now_filetime) && self.mode == mode && self.chain_runs()
    }
}

/// The heartbeats of a microphone's DEFAULT and RAW objects, as they were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureHeartbeats {
    /// Of the object of the ordinary streams ([`APO_CAPTURE_HEARTBEAT_PID`]).
    pub default: Option<ApoCaptureHeartbeat>,
    /// Of the object of the RAW streams ([`APO_CAPTURE_RAW_HEARTBEAT_PID`]).
    pub raw: Option<ApoCaptureHeartbeat>,
}

impl CaptureHeartbeats {
    /// The one that speaks for the microphone: the DEFAULT object's, unless it is gone or idle
    /// while the RAW object is there or at work.
    #[must_use]
    pub fn leading(&self, now_filetime: u64) -> Option<ApoCaptureHeartbeat> {
        let Some(raw) = self.raw.filter(|raw| raw.fresh_at(now_filetime)) else {
            return self.default;
        };
        match self.default {
            Some(default)
                if default.fresh_at(now_filetime)
                    && (default.chain_runs() || !raw.chain_runs()) =>
            {
                Some(default)
            }
            _ => Some(raw),
        }
    }

    /// Those written lately enough to say what happens now.
    pub fn fresh(&self, now_filetime: u64) -> impl Iterator<Item = ApoCaptureHeartbeat> + use<> {
        let both = [self.default, self.raw];
        both.into_iter()
            .flatten()
            .filter(move |heartbeat| heartbeat.fresh_at(now_filetime))
    }
}

/// Encode a capture heartbeat into its fixed 620-byte v1.0 layout.
#[must_use]
pub fn encode_capture_heartbeat(hb: &ApoCaptureHeartbeat) -> [u8; APO_CAPTURE_HEARTBEAT_LEN] {
    let mut out = [0_u8; APO_CAPTURE_HEARTBEAT_LEN];
    out[0..4].copy_from_slice(&APO_CAPTURE_HEARTBEAT_MAGIC);
    out[4..8].copy_from_slice(&APO_CAPTURE_HEARTBEAT_SCHEMA.to_le_bytes());
    out[8..12].copy_from_slice(&hb.pid.to_le_bytes());
    out[12..16].copy_from_slice(&hb.lock_serial.to_le_bytes());
    out[16..20].copy_from_slice(&hb.mode.to_le_bytes());
    out[20..24].copy_from_slice(&hb.applied_generation.to_le_bytes());
    out[24..26].copy_from_slice(&hb.applied_major.to_le_bytes());
    out[26..28].copy_from_slice(&hb.applied_minor.to_le_bytes());
    out[28..32].copy_from_slice(&(hb.state as u32).to_le_bytes());
    out[32..36].copy_from_slice(&hb.sample_rate.to_le_bytes());
    out[36..40].copy_from_slice(&hb.channels.to_le_bytes());
    out[40] = u8::from(hb.echo_cancel);
    out[41] = u8::from(hb.cap_held);
    // 42..44 reserved
    out[44..48].copy_from_slice(&(hb.echo_verdict as u32).to_le_bytes());
    let len = usize::from(hb.reference_len).min(APO_CAPTURE_REFERENCE_ID_MAX);
    out[48..50].copy_from_slice(&(len as u16).to_le_bytes());
    // 50..52 reserved
    for (idx, unit) in hb.reference_id.iter().take(len).enumerate() {
        let off = 52 + idx * 2;
        out[off..off + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let mut off = 52 + APO_CAPTURE_REFERENCE_ID_MAX * 2;
    out[off..off + 4].copy_from_slice(&hb.ref_rate.to_le_bytes());
    off += 4;
    out[off..off + 4].copy_from_slice(&hb.ref_channels.to_le_bytes());
    off += 4;
    out[off..off + 8].copy_from_slice(&hb.ref_packets.to_le_bytes());
    off += 8;
    out[off..off + 8].copy_from_slice(&hb.frames_total.to_le_bytes());
    off += 8;
    out[off..off + 8].copy_from_slice(&hb.processed_frames.to_le_bytes());
    off += 8;
    out[off..off + 8].copy_from_slice(&hb.written_at.to_le_bytes());
    off += 8;
    out[off..off + 8].copy_from_slice(&hb.budget_left_frames.to_le_bytes());
    out
}

/// Decode a capture heartbeat from untrusted bytes; wrong length, magic or schema gives `None`.
#[must_use]
pub fn decode_capture_heartbeat(bytes: &[u8]) -> Option<ApoCaptureHeartbeat> {
    if bytes.len() != APO_CAPTURE_HEARTBEAT_LEN || bytes[0..4] != APO_CAPTURE_HEARTBEAT_MAGIC {
        return None;
    }
    let schema = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if schema != APO_CAPTURE_HEARTBEAT_SCHEMA {
        return None;
    }
    let reference_len =
        u16::from_le_bytes(bytes[48..50].try_into().ok()?).min(APO_CAPTURE_REFERENCE_ID_MAX as u16);
    let mut reference_id = [0_u16; APO_CAPTURE_REFERENCE_ID_MAX];
    for (idx, slot) in reference_id.iter_mut().enumerate() {
        let off = 52 + idx * 2;
        *slot = u16::from_le_bytes(bytes[off..off + 2].try_into().ok()?);
    }
    let mut off = 52 + APO_CAPTURE_REFERENCE_ID_MAX * 2;
    let ref_rate = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
    off += 4;
    let ref_channels = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
    off += 4;
    let ref_packets = u64::from_le_bytes(bytes[off..off + 8].try_into().ok()?);
    off += 8;
    let frames_total = u64::from_le_bytes(bytes[off..off + 8].try_into().ok()?);
    off += 8;
    let processed_frames = u64::from_le_bytes(bytes[off..off + 8].try_into().ok()?);
    off += 8;
    let written_at = u64::from_le_bytes(bytes[off..off + 8].try_into().ok()?);
    off += 8;
    let budget_left_frames = u64::from_le_bytes(bytes[off..off + 8].try_into().ok()?);
    Some(ApoCaptureHeartbeat {
        pid: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
        lock_serial: u32::from_le_bytes(bytes[12..16].try_into().ok()?),
        mode: u32::from_le_bytes(bytes[16..20].try_into().ok()?),
        applied_generation: u32::from_le_bytes(bytes[20..24].try_into().ok()?),
        applied_major: u16::from_le_bytes(bytes[24..26].try_into().ok()?),
        applied_minor: u16::from_le_bytes(bytes[26..28].try_into().ok()?),
        state: ApoAckState::from_u32(u32::from_le_bytes(bytes[28..32].try_into().ok()?)),
        sample_rate: u32::from_le_bytes(bytes[32..36].try_into().ok()?),
        channels: u32::from_le_bytes(bytes[36..40].try_into().ok()?),
        echo_cancel: bytes[40] != 0,
        cap_held: bytes[41] != 0,
        echo_verdict: EchoVerdict::from_u32(u32::from_le_bytes(bytes[44..48].try_into().ok()?)),
        reference_len,
        reference_id,
        ref_rate,
        ref_channels,
        ref_packets,
        frames_total,
        processed_frames,
        written_at,
        budget_left_frames,
    })
}

// -------------------------------------------------------------------------------------------------
// Post-DSP meters (Volatile store, PID 4)
// -------------------------------------------------------------------------------------------------

/// Magic of the meter blob in the CAPX `Volatile` store.
pub const APO_METERS_MAGIC: [u8; 4] = *b"CFXM";
/// Schema version of the meter blob.
pub const APO_METERS_SCHEMA: u32 = 1;
/// Encoded meter length: 4+4+8+8+4+1+3+4+4+10*4 = 80.
pub const APO_METERS_LEN: usize = 80;

/// Post-DSP visualizer meters exported by the effect's non-RT thread.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ApoMeters {
    /// Cumulative post-DSP frames.
    pub frames_processed: u64,
    /// UTC `FILETIME` of the snapshot.
    pub written_at: u64,
    /// Stream sample rate.
    pub sample_rate: u32,
    /// Whether post-DSP audio is above the noise floor.
    pub active: bool,
    /// Left peak, finite 0..=1.
    pub peak_left: f32,
    /// Right peak, finite 0..=1.
    pub peak_right: f32,
    /// Ten-band spectrum magnitudes, finite 0..=1.
    pub spectrum: [f32; crate::NUM_SPECTRUM_BARS],
}

/// Clamp a meter value into finite 0..=1.
#[inline]
fn sanitise_meter(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl ApoMeters {
    /// Convert to the GUI's [`crate::messages::Meters`].
    #[must_use]
    pub fn to_meters(&self) -> crate::messages::Meters {
        crate::messages::Meters {
            spectrum: self.spectrum.map(sanitise_meter),
            peak_left: sanitise_meter(self.peak_left),
            peak_right: sanitise_meter(self.peak_right),
            processed_samples: self.frames_processed,
            sample_rate: self.sample_rate,
            active: self.active,
            ..crate::messages::Meters::default()
        }
    }
}

/// Encode meters into their fixed 80-byte layout.
#[must_use]
pub fn encode_apo_meters(m: &ApoMeters) -> [u8; APO_METERS_LEN] {
    let mut out = [0_u8; APO_METERS_LEN];
    out[0..4].copy_from_slice(&APO_METERS_MAGIC);
    out[4..8].copy_from_slice(&APO_METERS_SCHEMA.to_le_bytes());
    out[8..16].copy_from_slice(&m.frames_processed.to_le_bytes());
    out[16..24].copy_from_slice(&m.written_at.to_le_bytes());
    out[24..28].copy_from_slice(&m.sample_rate.to_le_bytes());
    out[28] = u8::from(m.active);
    out[32..36].copy_from_slice(&sanitise_meter(m.peak_left).to_le_bytes());
    out[36..40].copy_from_slice(&sanitise_meter(m.peak_right).to_le_bytes());
    for (idx, &band) in m.spectrum.iter().enumerate() {
        let off = 40 + idx * 4;
        out[off..off + 4].copy_from_slice(&sanitise_meter(band).to_le_bytes());
    }
    out
}

/// Decode meters from untrusted bytes; wrong length, magic or schema gives `None`; floats are
/// clamped to finite 0..=1.
#[must_use]
pub fn decode_apo_meters(bytes: &[u8]) -> Option<ApoMeters> {
    if bytes.len() != APO_METERS_LEN || bytes[0..4] != APO_METERS_MAGIC {
        return None;
    }
    let schema = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if schema != APO_METERS_SCHEMA {
        return None;
    }
    let mut spectrum = [0.0_f32; crate::NUM_SPECTRUM_BARS];
    for (idx, slot) in spectrum.iter_mut().enumerate() {
        let off = 40 + idx * 4;
        *slot = sanitise_meter(f32::from_le_bytes(bytes[off..off + 4].try_into().ok()?));
    }
    Some(ApoMeters {
        frames_processed: u64::from_le_bytes(bytes[8..16].try_into().ok()?),
        written_at: u64::from_le_bytes(bytes[16..24].try_into().ok()?),
        sample_rate: u32::from_le_bytes(bytes[24..28].try_into().ok()?),
        active: bytes[28] != 0,
        peak_left: sanitise_meter(f32::from_le_bytes(bytes[32..36].try_into().ok()?)),
        peak_right: sanitise_meter(f32::from_le_bytes(bytes[36..40].try_into().ok()?)),
        spectrum,
    })
}

// -------------------------------------------------------------------------------------------------
// Capture live meters (Volatile store, capture FMTID / PID 4 and 6) — magic "CFXN"
// -------------------------------------------------------------------------------------------------

/// Magic of the capture meters.
pub const APO_CAPTURE_METERS_MAGIC: [u8; 4] = *b"CFXN";
/// Schema version of the capture meters.
pub const APO_CAPTURE_METERS_SCHEMA: u32 = 1;
/// Fixed encoded capture meters length.
pub const APO_CAPTURE_METERS_LEN: usize = 200;
/// Maximum age of meters that are still shown, in 100 ns FILETIME ticks (half a second): the
/// effect writes some thirty a second while the microphone runs.
pub const APO_CAPTURE_METERS_MAX_AGE_TICKS: u64 = 5_000_000;

/// What the capture effect measures, written non-RT while [`ApoCaptureBlob::meters`] asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ApoCaptureMeters {
    /// Host process id.
    pub pid: u32,
    /// The lock they belong to ([`ApoCaptureHeartbeat::lock_serial`]).
    pub lock_serial: u32,
    /// UTC `FILETIME` when they were written.
    pub written_at: u64,
    /// The presence verdict.
    pub echo_verdict: EchoVerdict,
    /// Whether the canceller runs.
    pub echo_cancel: bool,
    /// The voice chain's readings. The calibration's accumulators, the far end's peak and the
    /// output lane's probe are not carried and stay at their defaults.
    pub meters: crate::messages::Meters,
    /// How the echo reference meets the microphone.
    pub alignment: CaptureAlignment,
}

impl ApoCaptureMeters {
    /// Whether they say what happens at `now_filetime`.
    #[must_use]
    pub const fn fresh_at(&self, now_filetime: u64) -> bool {
        self.pid != 0
            && match now_filetime.checked_sub(self.written_at) {
                Some(age) => age <= APO_CAPTURE_METERS_MAX_AGE_TICKS,
                None => false,
            }
    }
}

/// The meters' readings in their order on the wire, each with the range it is held in.
fn meter_values(m: &mut crate::messages::Meters) -> [(&mut f32, f32, f32); 12] {
    const DB: (f32, f32) = (-200.0, 60.0);
    [
        (&mut m.peak_left, 0.0, 1.0),
        (&mut m.peak_right, 0.0, 1.0),
        (&mut m.input_peak, 0.0, 1.0),
        (&mut m.input_rms_db, DB.0, DB.1),
        (&mut m.noise_floor_db, DB.0, DB.1),
        (&mut m.gate_reduction_db, 0.0, 200.0),
        (&mut m.compressor_reduction_db, 0.0, 200.0),
        (&mut m.deesser_reduction_db, 0.0, 200.0),
        (&mut m.denoise_reduction_db, -200.0, 200.0),
        (&mut m.dereverb_reduction_db, -200.0, 200.0),
        (&mut m.deesser_hz, 0.0, 200_000.0),
        (&mut m.voice_probability, 0.0, 1.0),
    ]
}

/// Encode capture meters into their fixed layout: magic (4), schema (4), pid (4), lock serial
/// (4), written_at (8), processed samples (8), sample rate (4), latency in frames (4), flags (4),
/// echo verdict (4), twelve readings (48), ten bands (40), two ages in µs (8), the
/// canceller's delay in ms plus one, or zero (4), reserved (12) and five counters (40). Little-endian.
#[must_use]
pub fn encode_capture_meters(m: &ApoCaptureMeters) -> [u8; APO_CAPTURE_METERS_LEN] {
    let mut out = [0_u8; APO_CAPTURE_METERS_LEN];
    let mut at = 0_usize;
    let mut put = |bytes: &[u8]| {
        out[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    let mut meters = m.meters;
    put(&APO_CAPTURE_METERS_MAGIC);
    put(&APO_CAPTURE_METERS_SCHEMA.to_le_bytes());
    put(&m.pid.to_le_bytes());
    put(&m.lock_serial.to_le_bytes());
    put(&m.written_at.to_le_bytes());
    put(&meters.processed_samples.to_le_bytes());
    put(&meters.sample_rate.to_le_bytes());
    put(&meters.latency_frames.to_le_bytes());
    let flags = u32::from(meters.active)
        | u32::from(meters.denoiser_running) << 1
        | u32::from(meters.deesser_running) << 2
        | u32::from(m.echo_cancel) << 3
        | u32::from(m.alignment.stamps_used) << 4;
    put(&flags.to_le_bytes());
    put(&(m.echo_verdict as u32).to_le_bytes());
    for (value, low, high) in meter_values(&mut meters) {
        put(&held_in(*value, low, high).to_le_bytes());
    }
    for band in meters.spectrum {
        put(&sanitise_meter(band).to_le_bytes());
    }
    put(&m.alignment.mic_age_us.to_le_bytes());
    put(&m.alignment.reference_age_us.to_le_bytes());
    let delay = m.alignment.delay_ms.map_or(0, |ms| ms.saturating_add(1));
    put(&delay.to_le_bytes());
    put(&[0; 12]);
    let a = &m.alignment;
    for counter in [
        a.packets,
        a.gap_frames,
        a.late_frames,
        a.dropped_frames,
        a.jumps,
    ] {
        put(&counter.to_le_bytes());
    }
    debug_assert_eq!(at, APO_CAPTURE_METERS_LEN);
    out
}

/// A reading held in its range; one that is not a number is the range's lower end.
fn held_in(value: f32, low: f32, high: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        low
    }
}

/// Decode capture meters from untrusted bytes: `None` for another length, magic or schema, and
/// every reading held in its range.
#[must_use]
pub fn decode_capture_meters(bytes: &[u8]) -> Option<ApoCaptureMeters> {
    if bytes.len() != APO_CAPTURE_METERS_LEN || bytes[0..4] != APO_CAPTURE_METERS_MAGIC {
        return None;
    }
    let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let long = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
    if word(4)? != APO_CAPTURE_METERS_SCHEMA {
        return None;
    }
    let flags = word(40)?;
    let flag = |bit: u32| flags >> bit & 1 != 0;
    let mut meters = crate::messages::Meters {
        processed_samples: long(24)?,
        sample_rate: word(32)?,
        latency_frames: word(36)?,
        active: flag(0),
        denoiser_running: flag(1),
        deesser_running: flag(2),
        ..crate::messages::Meters::default()
    };
    for (index, (value, low, high)) in meter_values(&mut meters).into_iter().enumerate() {
        *value = held_in(f32::from_bits(word(48 + index * 4)?), low, high);
    }
    for (index, band) in meters.spectrum.iter_mut().enumerate() {
        *band = sanitise_meter(f32::from_bits(word(96 + index * 4)?));
    }
    Some(ApoCaptureMeters {
        pid: word(8)?,
        lock_serial: word(12)?,
        written_at: long(16)?,
        echo_verdict: EchoVerdict::from_u32(word(44)?),
        echo_cancel: flag(3),
        meters,
        alignment: CaptureAlignment {
            stamps_used: flag(4),
            mic_age_us: word(136)?.cast_signed(),
            reference_age_us: word(140)?.cast_signed(),
            packets: long(160)?,
            gap_frames: long(168)?,
            late_frames: long(176)?,
            dropped_frames: long(184)?,
            jumps: long(192)?,
            delay_ms: word(144)?.checked_sub(1),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::DspCompat;
    use crate::reverb::ReverbDspParams;

    fn sample_blob() -> ApoControlBlob {
        let mut params = DspParams {
            power: true,
            mute: false,
            eq_on: true,
            effects: [0.1, 0.25, 0.5, 0.75, 1.0],
            num_bands: 10,
            filter_q: 1.5,
            master_gain_db: -3.5,
            balance: 2.0,
            volume_leveling_db: 3.5,
            compat: DspCompat::Windows,
            mode_reverb: ModeReverb::Hall { strength: 65 },
            ..DspParams::default()
        };
        params.band_center_hz[0] = 62.5;
        params.band_boost_db[9] = -4.0;
        let mut events = [0_u32; APO_EVENT_SLOTS];
        events[APO_EVENT_RESET_FILTER_STATE] = 7;
        events[APO_EVENT_REVERB_TAIL_STOPPED] = 3;
        ApoControlBlob {
            engaged: true,
            generation: 42,
            renewed_at: 134_000_000_000_000_000,
            lease_ms: APO_LEASE_MS,
            reset_filter_seq: 9,
            events,
            params,
            stages: ApoStages::default(),
            minor: 0,
            budget_frames: 0,
        }
    }

    #[test]
    fn blob_round_trips_and_has_the_frozen_v1_0_size() {
        let blob = sample_blob();
        let encoded = encode_apo_blob(&blob);
        assert_eq!(encoded.len(), 372);
        assert_eq!(APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0, 372);
        let decoded = decode_apo_blob(&encoded).expect("decodes");
        assert_eq!(decoded, blob);
    }

    #[test]
    fn written_blobs_use_the_minimal_minor_their_fields_need() {
        let header_minor = |bytes: &[u8]| u16::from_le_bytes([bytes[6], bytes[7]]);
        let header_len = |bytes: &[u8]| u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        // Off and Hall fit the frozen v1.0 body, even if the caller left a higher minor in the
        // struct: the wire stays v1.0 (372 bytes), readable by a v1.0 APO.
        let mut blob = sample_blob();
        blob.params.mode_reverb = ModeReverb::Off;
        for minor in [0, APO_BLOB_MINOR_V1_0, APO_BLOB_MINOR, u16::MAX] {
            blob.minor = minor;
            let encoded = encode_apo_blob(&blob);
            assert_eq!(encoded.len(), APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0);
            assert_eq!(header_minor(&encoded), APO_BLOB_MINOR_V1_0, "{minor}");
            assert_eq!(
                header_len(&encoded) as usize,
                APO_BLOB_BODY_LEN_V1_0,
                "{minor}"
            );
            assert_eq!(decode_apo_blob(&encoded).expect("decodes").minor, 0);
        }
        blob.params.mode_reverb = ModeReverb::Hall { strength: 60 };
        let encoded = encode_apo_blob(&blob);
        assert_eq!(encoded.len(), 372);
        assert_eq!(header_minor(&encoded), APO_BLOB_MINOR_V1_0);
        assert_eq!(
            decode_apo_blob(&encoded)
                .expect("decodes")
                .params
                .mode_reverb,
            ModeReverb::Hall { strength: 60 }
        );
        // A Custom snapshot requires and writes v1.1 (404 bytes); a caller cannot ask for less.
        blob.params.mode_reverb = ModeReverb::Custom(ReverbDspParams {
            algorithm: crate::reverb::ReverbAlgorithm::Plate,
            rt60_s: 1.8,
            ..ReverbDspParams::default()
        });
        for minor in [0, APO_BLOB_MINOR_V1_0, APO_BLOB_MINOR_V1_1] {
            blob.minor = minor;
            let encoded = encode_apo_blob(&blob);
            assert_eq!(encoded.len(), 404);
            assert_eq!(header_minor(&encoded), APO_BLOB_MINOR_V1_1, "{minor}");
            assert_eq!(
                header_len(&encoded) as usize,
                APO_BLOB_BODY_LEN_V1_1,
                "{minor}"
            );
            let decoded = decode_apo_blob(&encoded).expect("decodes");
            assert_eq!(decoded.minor, APO_BLOB_MINOR_V1_1);
            assert!(matches!(
                decoded.params.mode_reverb,
                ModeReverb::Custom(custom) if custom.algorithm == crate::reverb::ReverbAlgorithm::Plate
            ));
        }
    }

    #[test]
    fn every_dsp_field_is_on_the_wire() {
        let base = encode_apo_blob(&sample_blob());
        type Mutation = (&'static str, Box<dyn Fn(&mut DspParams)>);
        let mutations: Vec<Mutation> = vec![
            ("power", Box::new(|p| p.power = !p.power)),
            ("mute", Box::new(|p| p.mute = !p.mute)),
            ("eq_on", Box::new(|p| p.eq_on = !p.eq_on)),
            ("num_bands", Box::new(|p| p.num_bands = 5)),
            ("compat", Box::new(|p| p.compat = DspCompat::Linux)),
            ("mode_reverb", Box::new(|p| p.mode_reverb = ModeReverb::Off)),
            (
                "custom_reverb_algorithm",
                Box::new(|p| {
                    p.mode_reverb = ModeReverb::Custom(ReverbDspParams {
                        algorithm: crate::reverb::ReverbAlgorithm::Cathedral,
                        ..ReverbDspParams::default()
                    });
                }),
            ),
            (
                "custom_reverb_rt60",
                Box::new(|p| {
                    if let ModeReverb::Custom(ref mut params) = p.mode_reverb {
                        params.rt60_s = 3.5;
                    } else {
                        p.mode_reverb = ModeReverb::Custom(ReverbDspParams {
                            rt60_s: 3.5,
                            ..ReverbDspParams::default()
                        });
                    }
                }),
            ),
            (
                "custom_reverb_width",
                Box::new(|p| {
                    p.mode_reverb = ModeReverb::Custom(ReverbDspParams {
                        stereo_width: 0.5,
                        ..ReverbDspParams::default()
                    });
                }),
            ),
            ("effect", Box::new(|p| p.effects[2] = 0.125)),
            ("center", Box::new(|p| p.band_center_hz[31] = 20_000.0)),
            ("boost", Box::new(|p| p.band_boost_db[3] = 5.0)),
            ("filter_q", Box::new(|p| p.filter_q = 2.0)),
            ("master", Box::new(|p| p.master_gain_db = 4.0)),
            ("balance", Box::new(|p| p.balance = -1.0)),
            ("levelling", Box::new(|p| p.volume_leveling_db = 6.0)),
        ];
        for (name, mutate) in mutations {
            let mut blob = sample_blob();
            mutate(&mut blob.params);
            assert_ne!(encode_apo_blob(&blob), base, "{name} must change the wire");
        }
    }

    #[test]
    fn hostile_and_bad_containers_decode_to_none() {
        let good = encode_apo_blob(&sample_blob());
        assert!(decode_apo_blob(&[]).is_none());
        assert!(decode_apo_blob(&good[..good.len() - 1]).is_none());
        let mut longer = good.clone();
        longer.push(0);
        assert!(decode_apo_blob(&longer).is_none());
        let mut oversized = vec![0_u8; APO_BLOB_MAX_LEN + 1];
        oversized[..4].copy_from_slice(&APO_BLOB_MAGIC);
        assert!(decode_apo_blob(&oversized).is_none());

        let mut wrong_magic = good.clone();
        wrong_magic[0] = b'X';
        assert!(decode_apo_blob(&wrong_magic).is_none());

        let mut other_major = good.clone();
        other_major[4..6].copy_from_slice(&2_u16.to_le_bytes());
        assert!(decode_apo_blob(&other_major).is_none());

        let mut bad_len = good.clone();
        bad_len[8..12].copy_from_slice(&10_u32.to_le_bytes());
        assert!(decode_apo_blob(&bad_len).is_none());
    }

    #[test]
    fn higher_minor_ignores_the_tail_and_lower_knows_the_prefix() {
        let good = encode_apo_blob(&sample_blob());
        let mut newer = good.clone();
        newer[6..8].copy_from_slice(&7_u16.to_le_bytes());
        newer.extend_from_slice(&[0xAA; 12]);
        let body_len = (APO_BLOB_BODY_LEN_V1_0 + 12) as u32;
        newer[8..12].copy_from_slice(&body_len.to_le_bytes());
        let decoded = decode_apo_blob(&newer).expect("known prefix decodes");
        assert_eq!(decoded.generation, 42);
        assert_eq!(decoded.minor, 7);
        assert_eq!(decoded.params.master_gain_db, -3.5);
    }

    #[test]
    fn unknown_reverb_tag_and_hostile_bytes_sanitise() {
        let mut blob = sample_blob();
        blob.params.master_gain_db = f32::NAN;
        blob.params.filter_q = f32::INFINITY;
        blob.params.effects[0] = f32::NAN;
        let mut raw = encode_apo_blob(&blob);
        // Reverb tag sits after engaged(1)+gen(4)+renewed(8)+lease(4)+reset(8)+events(32)+5 flag
        // bytes: find it by offset from the body start.
        let tag = APO_BLOB_HEADER_LEN + 1 + 4 + 8 + 4 + 8 + 32 + 5;
        raw[tag] = 99;
        raw[tag + 1] = 250;
        let decoded = decode_apo_blob(&raw).expect("container valid");
        assert_eq!(decoded.params.mode_reverb, ModeReverb::Off);
        assert!(decoded.params.master_gain_db.is_finite());
        assert!(decoded.params.filter_q.is_finite());
        assert!(decoded.params.effects[0].is_finite());

        // Every byte position flipped in turn never panics and never decodes to garbage without
        // a valid container.
        for index in 0..raw.len() {
            let mut mutated = raw.clone();
            mutated[index] ^= 0xFF;
            let _ = decode_apo_blob(&mutated);
        }
    }

    #[test]
    fn v1_1_custom_reverbs_round_trip_and_v1_0_readers_take_them_as_off() {
        for algorithm in crate::reverb::ReverbAlgorithm::ALL {
            let config = crate::ReverbConfig::for_algorithm(algorithm);
            let params = ReverbDspParams {
                algorithm,
                strength: 65,
                ..config.resolve(65)
            };
            let mut blob = sample_blob();
            blob.params.mode_reverb = ModeReverb::Custom(params);
            blob.minor = 0; // the writer bumps to minor 1 for a Custom reverb
            let encoded = encode_apo_blob(&blob);
            assert_eq!(encoded.len(), APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_1);
            assert_eq!(encoded.len(), 404);
            assert_eq!(
                u16::from_le_bytes([encoded[6], encoded[7]]),
                APO_BLOB_MINOR_V1_1
            );
            assert_eq!(
                u32::from_le_bytes([encoded[8], encoded[9], encoded[10], encoded[11]]) as usize,
                APO_BLOB_BODY_LEN_V1_1
            );
            let tag = APO_BLOB_HEADER_LEN + 1 + 4 + 8 + 4 + 8 + 32 + 5;
            assert_eq!(encoded[tag], 2, "custom tag");
            assert_eq!(encoded[tag + 1], 65, "strength");
            let decoded = decode_apo_blob(&encoded).expect("v1.1 decodes");
            assert_eq!(decoded.minor, APO_BLOB_MINOR_V1_1);
            assert_eq!(decoded.params.mode_reverb, ModeReverb::Custom(params));
            assert_eq!(decoded.params.mode_reverb.strength(), Some(65));

            // A v1.0 reader (minor 0) knows no custom tag and safely takes it as Off: the same
            // bytes with the header claiming minor 0 still decode, tag 2 as Off.
            let mut old = encoded.clone();
            old[6..8].copy_from_slice(&0_u16.to_le_bytes());
            let read_as_v1_0 = decode_apo_blob(&old).expect("v1.0 prefix decodes");
            assert_eq!(read_as_v1_0.params.mode_reverb, ModeReverb::Off);

            // A higher minor's extra tail is ignored after the known v1.1 extension.
            let mut newer = encoded.clone();
            newer[6..8].copy_from_slice(&9_u16.to_le_bytes());
            newer.extend_from_slice(&[0xA5; 17]);
            newer[8..12].copy_from_slice(&((APO_BLOB_BODY_LEN_V1_1 + 17) as u32).to_le_bytes());
            let newer = decode_apo_blob(&newer).expect("higher minor decodes known prefix");
            assert_eq!(newer.minor, 9);
            assert_eq!(newer.params.mode_reverb, ModeReverb::Custom(params));
        }

        // A v1.1 tag says Custom but its extension is truncated: malformed -> disengaged (None).
        let params = DspParams {
            mode_reverb: ModeReverb::Custom(ReverbDspParams::default()),
            ..DspParams::default()
        };
        let mut blob = sample_blob();
        blob.params = params;
        let encoded = encode_apo_blob(&blob);
        let mut truncated = encoded[..APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0].to_vec();
        truncated[8..12].copy_from_slice(&(APO_BLOB_BODY_LEN_V1_0 as u32).to_le_bytes());
        assert!(decode_apo_blob(&truncated).is_none());
        // An unknown tag of minor 1 is still Off, even with an extension-looking tail.
        let mut unknown = encoded.clone();
        let tag = APO_BLOB_HEADER_LEN + 1 + 4 + 8 + 4 + 8 + 32 + 5;
        unknown[tag] = 3;
        assert_eq!(
            decode_apo_blob(&unknown)
                .expect("valid container")
                .params
                .mode_reverb,
            ModeReverb::Off
        );
    }

    #[test]
    fn v1_1_reverb_extension_sanitises_hostile_floats_and_algorithms() {
        let blob = ApoControlBlob {
            params: DspParams {
                mode_reverb: ModeReverb::Custom(ReverbDspParams {
                    algorithm: crate::reverb::ReverbAlgorithm::Ambient,
                    strength: 60,
                    ..ReverbDspParams::default()
                }),
                ..DspParams::default()
            },
            minor: APO_BLOB_MINOR_V1_1,
            ..ApoControlBlob::default()
        };
        let mut raw = encode_apo_blob(&blob);
        let base = APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0;
        raw[base] = 250; // unknown algorithm byte -> Hall
        raw[base + 4..base + 8].copy_from_slice(&f32::NAN.to_le_bytes());
        raw[base + 8..base + 12].copy_from_slice(&f32::INFINITY.to_le_bytes());
        raw[base + 12..base + 16].copy_from_slice(&f32::NAN.to_le_bytes());
        raw[base + 16..base + 20].copy_from_slice(&(-1.0e9_f32).to_le_bytes());
        let decoded = decode_apo_blob(&raw).expect("valid container");
        match decoded.params.mode_reverb {
            ModeReverb::Custom(params) => {
                assert_eq!(params.algorithm, crate::reverb::ReverbAlgorithm::Hall);
                assert_eq!(params.strength, 60);
                assert!(params.rt60_s.is_finite());
                assert!(params.pre_delay_ms.is_finite());
                assert!(params.wet_db.is_finite());
                assert!(params.damping_hz.is_finite());
                assert!(params.hp_hz.is_finite());
                assert!(params.lp_hz.is_finite());
                assert!(params.stereo_width.is_finite());
                assert!(params.wet_db >= crate::reverb::WET_DB_MIN);
            }
            other => panic!("expected custom reverb, got {other:?}"),
        }
        // Flipping any byte of the v1.1 blob never panics.
        for index in 0..raw.len() {
            let mut mutated = raw.clone();
            mutated[index] ^= 0xFF;
            let _ = decode_apo_blob(&mutated);
        }
    }

    #[test]
    fn lease_active_rules_no_unleased_blob_and_no_future_stamp() {
        let base_ft = 134_000_000_000_000_000_u64;
        let mut blob = sample_blob();
        blob.renewed_at = base_ft;
        assert!(blob.lease_active(base_ft));
        assert!(blob.lease_active(base_ft + 10_000 * 10_000));
        assert!(!blob.lease_active(base_ft + 10_000 * 10_000 + 1));
        // Any future stamp is stale, however small.
        assert!(!blob.lease_active(base_ft - 1));
        assert!(!blob.effective_engaged(base_ft - 1));

        let mut unleased = sample_blob();
        unleased.renewed_at = 0;
        assert!(!unleased.lease_active(base_ft));
        let mut zero_lease = sample_blob();
        zero_lease.lease_ms = 0;
        assert!(!zero_lease.lease_active(blob.renewed_at));
        // Out-of-range lease lengths are stale too, never clamped up.
        for bad_ms in [1_u32, APO_LEASE_MIN_MS - 1, APO_LEASE_MAX_MS + 1, u32::MAX] {
            let mut bad = sample_blob();
            bad.lease_ms = bad_ms;
            assert!(
                !bad.lease_active(blob.renewed_at),
                "{bad_ms} ms must be stale"
            );
        }
        // Decoding keeps zero lease as stale, never clamps it into a live lease.
        let mut zero_lease_encoded = encode_apo_blob(&zero_lease);
        let lease_at = APO_BLOB_HEADER_LEN + 1 + 4 + 8;
        zero_lease_encoded[lease_at..lease_at + 4].copy_from_slice(&0_u32.to_le_bytes());
        let decoded = decode_apo_blob(&zero_lease_encoded).expect("valid body");
        assert_eq!(decoded.lease_ms, 0);
        assert!(!decoded.lease_active(blob.renewed_at));
    }

    #[test]
    fn frame_budget_scales_with_rate_and_charges_down() {
        let base_ft = 134_000_000_000_000_000_u64;
        let mut blob = sample_blob();
        blob.renewed_at = base_ft;
        blob.lease_ms = APO_LEASE_MS;
        assert_eq!(blob.remaining_frames(base_ft, 48_000), 480_000);
        assert_eq!(
            blob.remaining_frames(base_ft + 2_000 * 10_000, 48_000),
            384_000
        );
        assert_eq!(blob.remaining_frames(base_ft, 44_100), 441_000);
        assert_eq!(
            blob.remaining_frames(base_ft + 10_000 * 10_000 + 1, 48_000),
            0
        );

        let published = blob.published_at(base_ft + 1_000 * 10_000, 48_000);
        assert!(published.engaged);
        assert_eq!(published.budget_frames, 432_000);
        assert_eq!(published.charge_budget(432_000), Some(0));
        assert_eq!(published.charge_budget(432_001), None);

        let stale = blob.published_at(base_ft + 11_000 * 10_000, 48_000);
        assert!(!stale.engaged);
        assert_eq!(stale.budget_frames, 0);
        assert_eq!(stale.charge_budget(1), None);
    }

    #[test]
    fn the_wish_for_the_microphones_meters_ends_with_the_lease() {
        let renewed_at = 134_000_000_000_000_000_u64;
        let blob = ApoCaptureBlob {
            renewed_at,
            lease_ms: APO_LEASE_MS,
            meters: true,
            ..ApoCaptureBlob::default()
        };
        let lease = u64::from(APO_LEASE_MS) * 10_000;
        assert!(blob.published_at(renewed_at + lease, 48_000).meters);
        assert!(!blob.published_at(renewed_at + lease + 1, 48_000).meters);
        assert!(!blob.published_at(renewed_at - 1, 48_000).meters);
        let unasked = ApoCaptureBlob {
            meters: false,
            ..blob
        };
        assert!(!unasked.published_at(renewed_at, 48_000).meters);
    }

    #[test]
    fn event_slots_are_monotonic_and_skip_zero() {
        let mut blob = ApoControlBlob::default();
        blob.bump_event(APO_EVENT_RESET_FILTER_STATE);
        assert_eq!(blob.events[0], 1);
        blob.events[1] = u32::MAX;
        blob.bump_event(1);
        assert_eq!(blob.events[1], 1);
        blob.bump_event(99); // out of range is ignored
    }

    #[test]
    fn heartbeat_round_trips_and_rejects_garbage() {
        let hb = ApoHeartbeat {
            pid: 1234,
            lock_serial: 9,
            mode: 0,
            applied_generation: 42,
            applied_major: APO_BLOB_MAJOR,
            applied_minor: APO_BLOB_MINOR,
            state: ApoAckState::Processing,
            sample_rate: 48_000,
            channels: 2,
            frames_total: 960_000,
            processed_frames: 480_000,
            written_at: 133_000_000_000_000_000,
            budget_left_frames: 432_000,
            known_minor: APO_BLOB_KNOWN_MINOR,
            channel_mask: 0x63F,
        };
        let encoded = encode_apo_heartbeat(&hb);
        assert_eq!(encoded.len(), APO_HEARTBEAT_LEN);
        assert_eq!(APO_HEARTBEAT_LEN, 80);
        assert_eq!(decode_apo_heartbeat(&encoded), Some(hb));
        assert_eq!(decode_apo_heartbeat(&encoded[..10]), None);
        let mut bad = encoded;
        bad[0] = 0;
        assert_eq!(decode_apo_heartbeat(&bad), None);
        let mut schema = encoded;
        schema[4] = 9;
        assert_eq!(decode_apo_heartbeat(&schema), None);
        // Unknown state values read as pass-through, never panic.
        let mut unknown_state = encoded;
        unknown_state[28..32].copy_from_slice(&999_u32.to_le_bytes());
        assert_eq!(
            decode_apo_heartbeat(&unknown_state).map(|h| h.state),
            Some(ApoAckState::PassThrough)
        );
    }

    #[test]
    fn meters_round_trip_and_sanitise_hostile_floats() {
        let m = ApoMeters {
            frames_processed: 480_000,
            written_at: 134_000_000_000_000_000,
            sample_rate: 48_000,
            active: true,
            peak_left: 0.75,
            peak_right: 0.62,
            spectrum: [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0],
        };
        let encoded = encode_apo_meters(&m);
        assert_eq!(encoded.len(), APO_METERS_LEN);
        assert_eq!(decode_apo_meters(&encoded), Some(m));
        assert_eq!(m.to_meters().peak_left, 0.75);
        assert_eq!(m.to_meters().processed_samples, 480_000);

        let mut corrupt = encoded;
        corrupt[32..36].copy_from_slice(&f32::NAN.to_le_bytes());
        corrupt[36..40].copy_from_slice(&f32::INFINITY.to_le_bytes());
        corrupt[40..44].copy_from_slice(&(-2.0_f32).to_le_bytes());
        corrupt[44..48].copy_from_slice(&(5.0_f32).to_le_bytes());
        let decoded = decode_apo_meters(&corrupt).expect("container valid");
        assert_eq!(decoded.peak_left, 0.0);
        assert_eq!(decoded.peak_right, 0.0);
        assert_eq!(decoded.spectrum[0], 0.0);
        assert_eq!(decoded.spectrum[1], 1.0);

        corrupt[0] = b'X';
        assert_eq!(decode_apo_meters(&corrupt), None);
        assert_eq!(decode_apo_meters(&encoded[..APO_METERS_LEN - 1]), None);
    }

    #[test]
    fn pe_machine_reads_only_well_formed_headers() {
        let make = |machine: u16| {
            let mut header = vec![0_u8; 128];
            header[0..2].copy_from_slice(b"MZ");
            header[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
            header[0x40..0x44].copy_from_slice(b"PE\0\0");
            header[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
            header
        };
        assert_eq!(
            pe_machine_from_bytes(&make(PE_MACHINE_AMD64)),
            Some(PE_MACHINE_AMD64)
        );
        assert_eq!(pe_machine_from_bytes(&make(0xAA64)), Some(0xAA64));
        assert_eq!(pe_machine_from_bytes(&make(0x14C)), Some(0x14C));
        // Short, wrong DOS magic, out-of-range e_lfanew or wrong PE signature: None, no panic.
        assert_eq!(pe_machine_from_bytes(&[]), None);
        assert_eq!(pe_machine_from_bytes(&make(PE_MACHINE_AMD64)[..0x30]), None);
        let mut not_mz = make(PE_MACHINE_AMD64);
        not_mz[0] = b'X';
        assert_eq!(pe_machine_from_bytes(&not_mz), None);
        let mut huge = make(PE_MACHINE_AMD64);
        huge[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(pe_machine_from_bytes(&huge), None);
        let mut raw = make(PE_MACHINE_AMD64);
        raw[0x40] = b'X';
        assert_eq!(pe_machine_from_bytes(&raw), None);
    }

    #[test]
    fn registration_dll_check_requires_compiled_path_and_x64_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let make_header = |machine: u16| {
            let mut header = vec![0_u8; 128];
            header[0..2].copy_from_slice(b"MZ");
            header[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
            header[0x40..0x44].copy_from_slice(b"PE\0\0");
            header[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
            header
        };
        let compiled = dir.path().join("crossfx_apo.dll");
        std::fs::write(&compiled, make_header(PE_MACHINE_AMD64)).expect("write");
        assert!(dll_is_native_x64(&compiled));
        let compiled_text = compiled.to_string_lossy().into_owned();
        assert!(inproc_matches_compiled(&compiled_text, &compiled));
        assert!(inproc_matches_compiled(
            &format!("  \"{}\"  ", compiled_text.to_uppercase()),
            &compiled
        ));
        // A foreign existing x64 file is still not our compiled DLL.
        let foreign = dir.path().join("other.dll");
        std::fs::write(&foreign, make_header(PE_MACHINE_AMD64)).expect("write");
        let foreign_text = foreign.to_string_lossy().into_owned();
        assert!(dll_is_native_x64(&foreign));
        assert!(!inproc_matches_compiled(&foreign_text, &compiled));
        assert!(!inproc_matches_compiled("", &compiled));
        assert!(!inproc_matches_compiled(&compiled_text, &foreign));
        // Non-PE, ARM64 and 32-bit images fail the x64 check even at the right path.
        let bad = dir.path().join("bad.dll");
        for bytes in [
            b"not a PE file".to_vec(),
            make_header(0xAA64),
            make_header(0x14C),
        ] {
            std::fs::write(&bad, bytes).expect("write");
            assert!(!dll_is_native_x64(&bad));
        }
        assert!(!dll_is_native_x64(&dir.path().join("missing.dll")));
    }

    #[test]
    fn decoders_are_total_for_every_length_up_to_the_wire_maximum() {
        let mut state = 0xD1B5_4A32_D192_ED03_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for len in 0..=APO_BLOB_MAX_LEN {
            let mut bytes = vec![0_u8; len];
            for b in &mut bytes {
                *b = next() as u8;
            }
            if len >= 16 && len % 3 == 0 {
                bytes[0..4].copy_from_slice(&APO_BLOB_MAGIC);
                bytes[4..6].copy_from_slice(&APO_BLOB_MAJOR.to_le_bytes());
                bytes[8..12].copy_from_slice(&((len - 16) as u32).to_le_bytes());
            }
            if len >= 8 && len % 5 == 0 {
                bytes[0..4].copy_from_slice(&APO_HEARTBEAT_MAGIC);
                bytes[4..8].copy_from_slice(&APO_HEARTBEAT_SCHEMA.to_le_bytes());
            }
            if len >= 8 && len % 7 == 0 {
                bytes[0..4].copy_from_slice(&APO_METERS_MAGIC);
                bytes[4..8].copy_from_slice(&APO_METERS_SCHEMA.to_le_bytes());
            }
            let _ = decode_apo_blob(&bytes);
            let _ = decode_apo_heartbeat(&bytes);
            let _ = decode_apo_meters(&bytes);
        }
    }

    #[test]
    fn random_bytes_never_panic_any_decoder_or_sanitiser() {
        // Deterministic xorshift64: property/fuzz sweep over arbitrary lengths and bytes.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..2_000 {
            let len = (next() as usize) % 512;
            let mut bytes = vec![0_u8; len];
            for b in &mut bytes {
                *b = next() as u8;
            }
            // Occasionally start from a valid header so the deeper body paths run on garbage.
            if round % 3 == 0 && len >= APO_BLOB_HEADER_LEN {
                bytes[0..4].copy_from_slice(&APO_BLOB_MAGIC);
                bytes[4..6].copy_from_slice(&APO_BLOB_MAJOR.to_le_bytes());
                let body_len = (len - APO_BLOB_HEADER_LEN) as u32;
                bytes[8..12].copy_from_slice(&body_len.to_le_bytes());
            }
            if round % 5 == 0 && len >= 4 {
                bytes[0..4].copy_from_slice(&APO_HEARTBEAT_MAGIC);
            }
            if round % 7 == 0 && len >= 4 {
                bytes[0..4].copy_from_slice(&APO_METERS_MAGIC);
            }
            let _ = decode_apo_blob(&bytes);
            let _ = decode_apo_heartbeat(&bytes);
            let _ = decode_apo_meters(&bytes);
            if let Some(m) = decode_apo_meters(&bytes) {
                let _ = m.to_meters();
            }
            if round % 17 == 0
                && len == APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0
                && let Some(mut blob) = decode_apo_blob(&bytes)
            {
                // Sanitised fields stay finite / bounded and published_at never panics.
                blob.params.sanitise();
                let _ = blob.published_at(u64::MAX, 48_000);
                let _ = blob.lease_active(0);
                let _ = blob.remaining_frames(123, 0);
                let _ = encode_apo_blob(&blob);
            }
        }
    }
}
