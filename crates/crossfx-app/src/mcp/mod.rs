//! The assistant bridge (`--mcp`) and the primitives shared with the running CrossFX.
//!
//! The bridge speaks newline-delimited JSON-RPC 2.0 on stdin/stdout. It opens no window, takes
//! no single-instance lock and reads no settings: every valid `tools/call` is handed to the
//! running application over its existing protected local control channel, as a protocol v2
//! frame ([`crate::ipc`]). There is no network transport, no listening socket and no token; who
//! may connect is decided by the channel's operating-system access rules, and by the
//! `mcp_enabled` switch the application checks. The volume/tone envelope lives only in memory
//! in the running application: after a restart the saved level, including assistant changes,
//! becomes the ceiling and the assistant cannot raise above it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub mod bridge;
pub mod governor;
pub mod schema;

/// How long one `tools/call` waits for the running CrossFX's answer over the control channel.
pub const MCP_CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest JSON-RPC line the bridge accepts, in bytes, without its newline.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// The longest name the assistant may send in a request, and the longest the application returns.
pub const MAX_NAME_CHARS: usize = 256;

/// The largest number of items any array argument may carry.
pub const MAX_ARGS: usize = 64;

/// One tool call, as it crosses the control channel from the bridge to the running application.
///
/// The tool names are the MCP tool names; the field names follow the tool schemas in
/// [`schema`]. The application re-validates every operation it receives ([`schema::validate_op`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum McpOp {
    GetStatus,
    ListPresets,
    ListDevices,
    ListApps,
    SetPower {
        on: bool,
    },
    SelectPreset {
        preset: String,
    },
    SelectOutputDevice {
        device: String,
    },
    SetMasterGain {
        db: f64,
    },
    SetBass {
        db: f64,
    },
    SetEffects {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clarity: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ambience: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surround: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dynamic_boost: Option<f64>,
    },
    SetEqBand {
        band: usize,
        gain_db: f64,
    },
    /// Since 1.3.0. A running CrossFX that does not know an operation refuses the whole frame by
    /// name, which the bridge turns into "older than this bridge".
    SetSpeedMode {
        mode: McpSpeedMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rate: Option<f64>,
    },
}

/// The speed modes as the assistant names them: the command line's names, with `normal` for the
/// mode whose key is `original` — beside the original FxSound that word would mislead.
///
/// Not [`crossfx_core::SpeedMode`] itself, which reads any unknown text as Normal, as a settings
/// file needs and a crafted frame must not get.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSpeedMode {
    Normal,
    Slowed,
    Speed,
    SlowedReverb,
}

impl McpSpeedMode {
    /// The names, in the window's order.
    pub const NAMES: [&'static str; 4] = ["normal", "slowed", "speed", "slowed_reverb"];

    /// The mode's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// The mode by its name, exactly as the schema spells it.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Normal, Self::Slowed, Self::Speed, Self::SlowedReverb]
            .into_iter()
            .find(|mode| mode.name() == name)
    }
}

impl From<crossfx_core::SpeedMode> for McpSpeedMode {
    fn from(mode: crossfx_core::SpeedMode) -> Self {
        use crossfx_core::SpeedMode;
        match mode {
            SpeedMode::Original => Self::Normal,
            SpeedMode::Slowed => Self::Slowed,
            SpeedMode::Speed => Self::Speed,
            SpeedMode::SlowedReverb => Self::SlowedReverb,
        }
    }
}

impl From<McpSpeedMode> for crossfx_core::SpeedMode {
    fn from(mode: McpSpeedMode) -> Self {
        match mode {
            McpSpeedMode::Normal => Self::Original,
            McpSpeedMode::Slowed => Self::Slowed,
            McpSpeedMode::Speed => Self::Speed,
            McpSpeedMode::SlowedReverb => Self::SlowedReverb,
        }
    }
}

/// The categories every error from the assistant surface names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpErrorCode {
    /// `mcp_enabled` is off in the running CrossFX.
    Disabled,
    /// No running CrossFX was found on its control channel (bridge-local; never on the wire).
    NotRunning,
    /// An argument failed validation, or a band index is outside the live ladder.
    Invalid,
    /// A named preset or playback device does not exist.
    NotFound,
    /// CrossFX refused the request, for example an envelope limit or unsaved edits.
    Refused,
    /// The bridge or the control channel failed unexpectedly.
    Internal,
    /// No answer arrived in time; the change may or may not have been applied.
    Timeout,
}

/// A structured error returned by a tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpError {
    pub code: McpErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl McpError {
    #[must_use]
    pub fn new(code: McpErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(McpErrorCode::Invalid, message)
    }

    #[must_use]
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(McpErrorCode::NotFound, message)
    }

    #[must_use]
    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(McpErrorCode::Refused, message)
    }

    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(McpErrorCode::Internal, message)
    }

    #[must_use]
    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(McpErrorCode::Timeout, message)
    }
}

/// The application-side result of one [`McpOp`]: its value on success, its error otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<McpError>,
}

impl McpResult {
    #[must_use]
    pub fn ok(value: Value) -> Self {
        Self {
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    #[must_use]
    pub fn err(error: McpError) -> Self {
        Self {
            ok: false,
            value: None,
            error: Some(error),
        }
    }
}

/// Whether `c` is invisible or line-breaking text that must not be echoed to the assistant or
/// carried in a request name: control characters (Cc), Unicode format characters (Cf), and the
/// line and paragraph separators (Zl, Zp).
#[must_use]
pub fn is_hidden_text(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{13455}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0001}'
                | '\u{E0020}'..='\u{E007F}'
        )
}

/// Clean a device or application display name for the assistant: no control characters or
/// invisible formatting characters, at most `max_chars` characters, trimmed at the ends.
#[must_use]
pub fn clean_text_within(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|c| !is_hidden_text(*c))
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Clean a device or application display name for the assistant: no control or invisible
/// characters, at most [`MAX_NAME_CHARS`] characters, trimmed at the ends.
#[must_use]
pub fn clean_text(value: &str) -> String {
    clean_text_within(value, MAX_NAME_CHARS)
}

/// Whether a name sent by the assistant is one it could have received: non-empty, at most
/// [`MAX_NAME_CHARS`] characters and no control or invisible characters.
pub fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_NAME_CHARS
        && !value.chars().any(is_hidden_text)
}

/// Round a number for display in a tool answer, without negative zero.
#[must_use]
pub fn round3(value: f64) -> f64 {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_strips_control_invisible_and_separator_characters_and_caps_length() {
        assert_eq!(clean_text("  Speakers\u{7}\n / real  "), "Speakers / real");
        assert_eq!(clean_text("A\u{202E}B\u{200B}C\u{2028}D\u{2029}E"), "ABCDE");
        assert_eq!(clean_text(&"x".repeat(400)).chars().count(), MAX_NAME_CHARS);
        assert_eq!(clean_text("\u{0}\r\n"), "");
        assert_eq!(clean_text_within("abcdef", 3), "abc");
        assert_eq!(
            clean_text(
                "A\u{0600}\u{0605}\u{06DD}\u{070F}\u{0890}\u{0891}\u{08E2}\
                 \u{061C}\u{180E}\u{2060}\u{206F}\u{FFF9}\u{110BD}\u{13430}\u{13455}\u{E0001}B"
            ),
            "AB"
        );
    }

    #[test]
    fn valid_name_is_strict_about_length_and_controls_and_invisible_characters() {
        assert!(valid_name("General"));
        assert!(valid_name(&"я".repeat(MAX_NAME_CHARS)));
        assert!(!valid_name(""));
        assert!(!valid_name(&"я".repeat(MAX_NAME_CHARS + 1)));
        assert!(!valid_name("Speakers\n"));
        for hidden in [
            "\u{202E}",
            "\u{200B}",
            "\u{2028}",
            "\u{2029}",
            "\u{FEFF}",
            "\u{0600}",
            "\u{0605}",
            "\u{06DD}",
            "\u{070F}",
            "\u{0890}",
            "\u{0891}",
            "\u{08E2}",
            "\u{061C}",
            "\u{180E}",
            "\u{13430}",
            "\u{13455}",
            "\u{FFFB}",
            "\u{E007F}",
        ] {
            assert!(is_hidden_text(hidden.chars().next().unwrap()), "{hidden:?}");
            assert!(!valid_name(&format!("Speakers{hidden}")), "{hidden:?}");
            assert_eq!(clean_text(&format!("Speakers{hidden}")), "Speakers");
        }
    }

    #[test]
    fn an_op_frame_round_trips_through_json() {
        let op = McpOp::SetEffects {
            clarity: Some(2.0),
            ambience: None,
            surround: Some(1.5),
            dynamic_boost: None,
        };
        let text = serde_json::to_string(&op).expect("serialise");
        assert!(text.contains("set_effects"), "{text}");
        assert_eq!(serde_json::from_str::<McpOp>(&text).expect("parse"), op);
    }

    #[test]
    fn the_speed_modes_cross_the_channel_by_name_and_no_other_name_is_read() {
        for mode in crossfx_core::SpeedMode::ALL {
            let named = McpSpeedMode::from(mode);
            assert_eq!(crossfx_core::SpeedMode::from(named), mode);
            assert_eq!(McpSpeedMode::parse(named.name()), Some(named));
            assert_eq!(
                serde_json::to_value(named).expect("json"),
                Value::from(named.name())
            );
        }
        let read = |text: &str| serde_json::from_str::<McpOp>(text);
        assert_eq!(
            read(r#"{"op":"set_speed_mode","mode":"slowed"}"#).expect("parse"),
            McpOp::SetSpeedMode {
                mode: McpSpeedMode::Slowed,
                rate: None
            }
        );
        // `SpeedMode` would read these as Normal.
        for mode in ["fast", "original", "Slowed", ""] {
            assert!(McpSpeedMode::parse(mode).is_none(), "{mode:?}");
            assert!(
                read(&format!(r#"{{"op":"set_speed_mode","mode":"{mode}"}}"#)).is_err(),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn every_error_code_spells_as_the_protocol_names_it() {
        let code = serde_json::to_string(&McpErrorCode::NotRunning).expect("json");
        assert_eq!(code, "\"not_running\"");
        let error = McpError::invalid("bad").with_data(serde_json::json!({"field": "db"}));
        let back: McpError = serde_json::from_str(&serde_json::to_string(&error).unwrap()).unwrap();
        assert_eq!(back, error);
    }
}
