//! Every string the interface hands to `tr` has a translation in every language.
//!
//! `tr` falls back to its key, so a string that was never translated looks like English and
//! reads as deliberate. That is how the 0.3.0 microphone readouts — `Gate`, `Compressor`,
//! `De-esser`, `Denoise` and their two status words — shipped in English to twenty-eight
//! languages without anyone noticing. This audit is what notices: it reads the source of the
//! two crates that draw text, gathers what they pass to `tr`, and checks each string against
//! every language's table built the way the app builds it at run time, the original's with
//! CrossFX's additions layered over it.
//!
//! A source scan rather than a hand-kept list, because a hand-kept list is the thing that was
//! missing. It reads a literal, an `if` or a `match` whose every branch is a literal, and a
//! `const NAME: &str` or `const NAME: [&str; N]` declared anywhere in the two crates. What it
//! cannot read — a variable, a method call, a branch that is either — it does not pass over in
//! silence, which is how the 0.3.0 strings slipped by (they reached `tr` as a meter's `name`):
//! every such argument is listed in [`INDIRECT_CALLS`] with the strings it can carry, and a new
//! one fails `every_argument_the_scan_cannot_read_is_listed_with_its_strings` until someone
//! lists it.
//!
//! The strings that name the program say CrossFX, and the original's name stays only in the ones
//! that mean the original FxSound ([`MEAN_THE_ORIGINAL`]); the original's four strings that name
//! the program are read under CrossFX's keys (`crossfx_core::i18n::RENAMED_ORIGINALS`). The name
//! audit holds the translations to that both ways: none brings a name its English does not have,
//! and every port translation names CrossFX as often as its English does and the original wherever
//! its English does — save one Russian and one Ukrainian sentence that need not name the program
//! ([`NAME_CROSSFX_LESS_OFTEN`]). The grammar guard, provenance and the derived values below hold
//! the four strings the original's tables give.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crossfx_core::audio_mode::{Entry, InputEntry, InputReason, Reason};
use crossfx_core::i18n::{Catalogue, LANGUAGES, RENAMED_ORIGINALS};
use crossfx_core::{
    DeEsserMode, DenoiseChannelMode, DenoiseChannelsOverride, DenoiseLevel, DereverbLevel,
    DeviceDirection, EchoListening, Effect, NoiseSuppressionOverride, PageAction, ReverbAlgorithm,
    SpeedMode, WindowsParity,
};

/// The crates that draw text, relative to this one. Everything else passes strings *to* them.
const DRAWING_CRATES: [&str; 2] = ["../crossfx-ui/src", "../crossfx-app/src"];

/// Crates that draw nothing but translate text the window shows: the audio engine, whose warnings
/// about one Bluetooth headset on both lanes (`ONE_HEADSET_ON_BOTH_LANES`), about an application
/// left on its lane's preset (`TOO_MANY_APPLICATION_PRESETS`) and, on Windows, about the original
/// FxSound holding the virtual device (`ORIGINAL_FXSOUND_RUNNING`) are looked up on the audio
/// thread and arrive translated. Their calls to `tr` and their string constants are read as the
/// drawing crates' are; their string tables are node names, not keys, and are left alone.
const TRANSLATING_CRATES: [&str; 1] = ["../crossfx-audio/src"];

/// Every argument the drawing crates pass to `tr` that the scan cannot read, as written (spaces
/// collapsed), with the strings it can carry.
///
/// An empty list means the strings are audited by another route: a core enum's labels by
/// `every_label_a_core_enum_hands_to_tr_is_translated_in_every_language`, and `tip` — one of
/// the equalizer's band tooltips — through the string table the scan gathers whole.
const INDIRECT_CALLS: &[(&str, &[&str])] = &[
    // The tuning by ear: why a place of the sweep is not raised (`output_calibration/sweep.rs`
    // of the app) and the name of the page's kind (`output_calibration/by_ear.rs`).
    (
        "match refusal { Refusal::Null => SWEEP_DIPS, Refusal::Edge => SWEEP_EDGE, }",
        &[
            "Narrow dips high in the treble are not raised: that would only strain the headphones.",
            "The tone fades away at the top here, so it is not raised.",
        ],
    ),
    (
        "match self { Self::Sweep => SWEEP, Self::Tone => TONAL_BALANCE, }",
        &["Sweep", "Tonal balance"],
    ),
    // `SettingsTab::nav_label` and `pane_title` in `dialogs/settings.rs`.
    (
        "tab.nav_label()",
        &[
            "Audio",
            "General",
            "Help",
            "Microphone",
            "Applications",
            "Browser",
            "Appearance",
            "Assistant",
            "Experimental",
        ],
    ),
    (
        "self.state.tab.pane_title()",
        &[
            "Audio",
            "General Preferences",
            "Help",
            "Microphone",
            "Applications",
            "Browser",
            "Appearance",
            "Assistant (MCP)",
            "Experimental",
        ],
    ),
    // `HotkeyCommand::label` in `hotkeys.rs`.
    (
        "command.label()",
        &[
            "Turn CrossFX On/Off",
            "Open/Close CrossFX",
            "Use Next Preset",
            "Use Previous Preset",
            "Change Playback Device",
            "Use Next Speed Mode",
        ],
    ),
    // `HotkeyPane::note` in `dialogs/settings.rs`.
    (
        "note",
        &[
            "This desktop has no global shortcuts portal. Bind these commands in your \
             compositor's configuration: each one reaches the running CrossFX.",
            "Your desktop assigns the keys: it asks you for them.",
            "The desktop did not set the shortcuts up.",
        ],
    ),
    // The tray tooltip's device line in `tray.rs`.
    ("key", &["Output: ", "Input: "]),
    // `widgets/equalizer.rs`: an element of `BAND_TOOLTIPS`.
    ("tip", &[]),
    // Core enums.
    ("direction.label()", &[]),
    ("noise.label()", &[]),
    ("channels.label()", &[]),
    ("deesser.label()", &[]),
    ("dereverb.label()", &[]),
    ("choice.label()", &[]),
    // The calibration wizard's recommended denoiser level (`crossfx-app/src/calibration.rs`).
    ("self.denoise.label()", &[]),
    ("effect.label()", &[]),
    ("effect.tooltip()", &[]),
    // The Experimental pane's positions and hint (`WindowsParity::label` and `hint`).
    ("shown.hint()", &[]),
    ("shown.label()", &[]),
    ("level.label()", &[]),
    // The speed modes (`SpeedMode::label`, item 3.10).
    ("mode.label()", &[]),
    ("SpeedMode::SlowedReverb.label()", &[]),
    // The keys on the page (`PageAction::label`, `dialogs/browser_extras.rs`).
    ("action.label()", &[]),
    ("by.label()", &[]),
    // The words of the CFX badge's panel (`PAGE_TEXT` in `crossfx-app/src/browser/api.rs`).
    (
        "page_word",
        &[
            "Speed mode of CrossFX",
            "Rule for this site",
            "This tab only",
            "Slower",
            "Faster",
            "Normal speed",
            "Set A",
            "Set B",
            "Stop repeat",
            "Hide until reload",
            "Live stream: the speed stays normal",
        ],
    ),
    // The reverb types (`ReverbAlgorithm::label`, Slowed + Reverb).
    ("algorithm.label()", &[]),
    // The six acoustic reverb sliders (`ReverbField::caption` in `dialogs/settings.rs`).
    (
        "field.caption()",
        &[
            "Decay (RT60)",
            "Pre-delay",
            "Damping",
            "Low cut",
            "High cut",
            "Stereo width",
        ],
    ),
    // The sound mode's entries and reasons (`Entry::label`, `Reason::label`, item 3.5;
    // `crossfx-ui/src/modes.rs`).
    ("entry.label()", &[]),
    ("reason.label()", &[]),
    // The line under "Smooth moves in WirePlumber" (`WirePlumberHook::line` in
    // `dialogs/settings.rs`).
    (
        "hook.line()",
        &[
            "Fades the sound WirePlumber moves, as when the desktop picks another device. Changes \
             WirePlumber's settings.",
            "Needs WirePlumber 0.5 or newer.",
            "WirePlumber takes the change when it restarts.",
            "WirePlumber could not be restarted here. It takes the change at your next login.",
        ],
    ),
    // The import window's notice in `dialogs/presets.rs`, which the app files under its English
    // key (`crossfx-app/src/app.rs`, `handle_import`).
    (
        "notice",
        &["Preset files not found in the selected folder."],
    ),
    // The speed modes (`crossfx-app/src/app/speed.rs`) tell the Windows engine's warning about the
    // original FxSound by its text; the string is the engine's, audited with `crossfx-audio`.
    ("crossfx_audio::ORIGINAL_FXSOUND_RUNNING", &[]),
    // `items` in `dialogs/effect_setup.rs`: its captions and paragraphs.
    (
        "text",
        &[
            "CrossFX's effect is set up on this device.",
            "CrossFX's effect is not set up on this device yet.",
            "Audio enhancements are off",
            "While they are off, Windows runs no effect on this device, CrossFX's included.",
            "The maker's effects start too, if the device has any. Removing CrossFX's effect turns the enhancements off again.",
            "Audio enhancements",
            "CrossFX turned them on. Removing CrossFX's effect turns them off again.",
            "The maker's own effects",
            "The microphone's maker has set up effects of its own. Choose how CrossFX's effect runs with them. Removing it brings the maker's settings back exactly as they were.",
            "The voice may be cleaned twice. If Windows cannot run them together, it may turn off every effect of this microphone: then choose the other way.",
            "CrossFX's effect takes the maker's place. Effects that the maker has put elsewhere in Windows keep running.",
            "Programs that ask for the raw microphone",
            "Such browsers and call programs usually remove noise and echo themselves, so the voice may be processed twice. Windows decides whether it runs the effect for them.",
            "Not possible together with the maker's effects.",
            "Exclusive control",
            "A program that takes exclusive control of the device bypasses CrossFX's effect.",
            "Such programs then share the device, or cannot use it. Removing CrossFX's effect brings the setting back.",
            "Windows does not say how this is set.",
            "Known from another port",
            "With the same choices as there. The other port keeps its own.",
            "Not possible on this device.",
            "“Remove APO…” brings back everything CrossFX changed on this device.",
            "Starts after Windows restarts",
        ],
    ),
    // The two ways to run beside the maker's effects, in `dialogs/effect_setup.rs`; and the other
    // ways on from a page of the hearing check (`ways_on` in
    // `dialogs/output_calibration/hearing.rs`).
    (
        "label",
        &[
            "Together with the maker's effects",
            "Instead of the maker's effect",
            "Start again",
            "Skip this ear",
        ],
    ),
    // The hearing check in `dialogs/output_calibration/hearing.rs`: the way on (`ways_on`), what
    // is said between the tones (`asking`), the sides of its graph (`graph`), and the note about
    // the maker's effects in the filled pages of the tests (`every_stage`).
    ("on", &["Continue", "Try again", "Start again"]),
    ("now", &["Did you hear it?", "Playing…"]),
    ("name", &["Both ears", "Left ear", "Right ear"]),
    (
        "super::PROCESSED_BY",
        &["%s is processing the sound of this device. Switch it off to calibrate or measure."],
    ),
    // What the hearing check says over its buttons (`Wizard::hearing_message` in
    // `crossfx-app/src/output_calibration/hearing.rs`), whose arms are constants.
    (
        "match said { Said::VolumeChanged => VOLUME_CHANGED, Said::OutputChanged => \
         OUTPUT_CHANGED, Said::TurnUp => TURN_UP, Said::HeardSilence => HEARD_SILENCE, \
         Said::Disagree => ANSWERS_DISAGREE, // Only behind the effect is the volume the user has \
         at hand behind the tones too. Said::NothingHeard if self.context.mode == \
         Some(Entry::Apo) => NO_SOUND_HEARD, Said::NothingHeard => NO_SOUND_HEARD_HERE, }",
        &[
            "The volume changed, so the check has to start again.",
            "The sound output changed, so the check has to start again.",
            "Turn the volume up and try again.",
            "You answered \"heard\" to silence several times. Try this ear again.",
            "The answers for this ear do not agree. Try again.",
            "No sound was heard. Turn the volume up a little and start again.",
            "No sound was heard. CrossFX's volume does not change these sounds: turn up the \
             headphones, speakers or device itself.",
        ],
    ),
    // The notices with a device's name in `app/effect_setup.rs`.
    (
        "template",
        &[
            "“%s” was not set up as you chose. Open its options in CrossFX's settings to see how it is set now.",
            "“%s” could not be set up as you chose: its settings stay as they were.",
            "CrossFX's effect was set up on “%s”, but another microphone is in use now.",
        ],
    ),
];

// ---------------------------------------------------------------------------------------------
// Reading the source
// ---------------------------------------------------------------------------------------------

/// Decode the body of a Rust string literal, `src` starting just after its opening quote.
///
/// Returns the text and how many bytes the body and its closing quote took. Handles the escapes
/// the interface actually uses — `\"`, `\\`, `\n`, `\t` — and a backslash at the end of a line,
/// which continues the literal on the next line without its leading whitespace. `None` for a
/// literal that never closes.
fn string_literal(src: &str) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = src.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, at + 1)),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '0' => out.push('\0'),
                'u' => {
                    if chars.next()?.1 != '{' {
                        return None;
                    }
                    let mut hex = String::new();
                    loop {
                        let (_, h) = chars.next()?;
                        if h == '}' {
                            break;
                        }
                        hex.push(h);
                    }
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                '\n' | '\r' => {
                    while chars.peek().is_some_and(|(_, w)| w.is_whitespace()) {
                        chars.next();
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// How many bytes the character literal `src` starts with takes — `'"'`, `'\''`, `'\u{2026}'` —
/// or `None` when the quote begins a lifetime instead.
fn char_literal(src: &str) -> Option<usize> {
    let rest = src.strip_prefix('\'')?;
    let mut chars = rest.chars();
    let body = match chars.next()? {
        '\\' => match chars.next()? {
            'u' => rest.find('}')? + 1,
            escaped => 1 + escaped.len_utf8(),
        },
        c => c.len_utf8(),
    };
    rest.get(body..)?.starts_with('\'').then_some(1 + body + 1)
}

/// Where in `src` the first place that `stop` accepts is, looking only at places outside a
/// string literal, a character literal and a `//` comment, and not inside a bracket opened in
/// `src`. `None` when there is none, when a bracket closes that `src` did not open, or when a
/// literal never closes. Raw strings are not read; the interface passes none to `tr`.
fn top_level(src: &str, stop: impl Fn(&str) -> bool) -> Option<usize> {
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(c) = src[at..].chars().next() {
        let rest = &src[at..];
        if depth == 0 && stop(rest) {
            return Some(at);
        }
        match c {
            '"' => {
                let (_, used) = string_literal(&rest[1..])?;
                at += 1 + used;
                continue;
            }
            '\'' => {
                if let Some(used) = char_literal(rest) {
                    at += used;
                    continue;
                }
            }
            '/' if rest.starts_with("//") => {
                at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        at += c.len_utf8();
    }
    None
}

/// The first argument of a call, `src` starting just after its opening parenthesis: everything up
/// to the comma or the closing parenthesis that is not inside a bracket, a literal or a comment.
/// `None` for a call that never closes.
fn first_argument(src: &str) -> Option<&str> {
    top_level(src, |rest| rest.starts_with([',', ')', ']', '}'])).map(|end| &src[..end])
}

/// `src` without the whitespace and `//` comments it starts with.
fn skip_space(mut src: &str) -> &str {
    loop {
        src = src.trim_start();
        match src.strip_prefix("//") {
            Some(comment) => src = comment.split_once('\n').map_or("", |(_, next)| next),
            None => return src,
        }
    }
}

/// `src` after the keyword `word` it starts with; `None` when it does not start with it, which
/// `iffy` does not with `if`.
fn keyword<'a>(src: &'a str, word: &str) -> Option<&'a str> {
    let rest = src.strip_prefix(word)?;
    (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then_some(rest)
}

/// The inside of the `{ … }` block `src` starts with, and what follows its closing brace.
fn block(src: &str) -> Option<(&str, &str)> {
    let inner = skip_space(src).strip_prefix('{')?;
    let close = top_level(inner, |rest| rest.starts_with([')', ']', '}']))?;
    Some((&inner[..close], &inner[close + 1..]))
}

/// The keys an expression made of nothing but string literals can be: a literal, a block around
/// one, or an `if` or a `match` whose every branch is one of these, in the order written.
///
/// `None` for anything else, and for an `if` or a `match` with a single branch the scan cannot
/// read — `if c { "On" } else { name }` — because taking its literals as all it can be is exactly
/// the silence the audit exists to break: `name` is a string no test would look at.
fn expression_keys(expr: &str) -> Option<Vec<String>> {
    let expr = skip_space(expr).trim_end();
    if let Some(body) = expr.strip_prefix('"') {
        let (text, used) = string_literal(body)?;
        return skip_space(&body[used..]).is_empty().then(|| vec![text]);
    }
    if expr.starts_with('{') {
        let (inner, after) = block(expr)?;
        return if skip_space(after).is_empty() {
            expression_keys(inner)
        } else {
            None
        };
    }
    if let Some(rest) = keyword(expr, "if") {
        return if_keys(rest);
    }
    if let Some(rest) = keyword(expr, "match") {
        return match_keys(rest);
    }
    None
}

/// The keys of `if … { a } else if … { b } else { c }`, `src` starting after the first `if`.
///
/// A condition that holds a brace outside brackets — `if let Mode { level } = mode {` — is taken
/// as ending at it; the branch read is then the pattern's, which is not a literal, so the argument
/// is named rather than misread.
fn if_keys(src: &str) -> Option<Vec<String>> {
    let mut keys = Vec::new();
    let mut condition = src;
    loop {
        let open = top_level(condition, |rest| rest.starts_with('{'))?;
        let (branch, after) = block(&condition[open..])?;
        keys.extend(expression_keys(branch)?);
        // Without an `else`, an `if` is `()`, not a string.
        let otherwise = keyword(skip_space(after), "else")?;
        match keyword(skip_space(otherwise), "if") {
            Some(next) => condition = next,
            None => {
                let (branch, after) = block(otherwise)?;
                keys.extend(expression_keys(branch)?);
                return skip_space(after).is_empty().then_some(keys);
            }
        }
    }
}

/// The keys of `match … { P => a, Q if g => { b } … }`, `src` starting after `match`.
fn match_keys(src: &str) -> Option<Vec<String>> {
    let open = top_level(src, |rest| rest.starts_with('{'))?;
    let (mut arms, after) = block(&src[open..])?;
    if !skip_space(after).is_empty() {
        return None;
    }
    let mut keys = Vec::new();
    loop {
        arms = skip_space(arms);
        if arms.is_empty() {
            // A `match` with no arms is `!`, not a string.
            return (!keys.is_empty()).then_some(keys);
        }
        let arrow = top_level(arms, |rest| rest.starts_with("=>"))?;
        // A pattern and its guard hold no comma outside brackets: one here is the tail of the
        // previous arm's body, `{ "x" }.to_uppercase(),`, which the scan did not read.
        if top_level(&arms[..arrow], |rest| rest.starts_with([',', ';'])).is_some() {
            return None;
        }
        let body = skip_space(&arms[arrow + "=>".len()..]);
        let end = if body.starts_with('{') {
            let (_, after) = block(body)?;
            body.len() - after.len()
        } else {
            top_level(body, |rest| rest.starts_with(',')).unwrap_or(body.len())
        };
        keys.extend(expression_keys(&body[..end])?);
        arms = skip_space(&body[end..]);
        arms = arms.strip_prefix(',').unwrap_or(arms);
    }
}

/// An identifier spelled the way a constant is: `SCREAMING_SNAKE_CASE`, digits allowed.
fn constant_name(src: &str) -> &str {
    let end = src
        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(src.len());
    &src[..end]
}

/// The string constants one file declares, by name: `const NAME: &str = "…"` yields one string,
/// `const NAME: [&str; N] = ["…", …]` every string in the table.
///
/// The only string table the drawing crates declare is the equalizer's band tooltips, and it
/// exists to be translated; so a table's strings are taken as keys whether or not a `tr` call
/// naming the table is found, because the call passes an element, not the name.
fn constants(src: &str) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::new();
    let mut rest = src;
    while let Some(at) = rest.find("const ") {
        rest = &rest[at + "const ".len()..];
        let name = constant_name(rest);
        if name.is_empty() {
            continue;
        }
        let Some((ty, value)) = rest[name.len()..].split_once('=') else {
            break;
        };
        let ty = ty.trim().trim_start_matches(':').trim();
        let value = value.trim_start();
        let mut items = Vec::new();
        if ty == "&str" || ty == "&'static str" {
            if let Some((text, _)) = value.strip_prefix('"').and_then(string_literal) {
                items.push(text);
            }
        } else if ty.starts_with("[&str;") || ty == "&[&str]" {
            let mut body = value.strip_prefix('[').unwrap_or("");
            loop {
                body = body.trim_start();
                if let Some(after) = body.strip_prefix(',') {
                    body = after;
                } else if let Some(after) = body.strip_prefix("//") {
                    body = after.split_once('\n').map_or("", |(_, next)| next);
                } else if let Some(after) = body.strip_prefix('"') {
                    let Some((text, used)) = string_literal(after) else {
                        break;
                    };
                    items.push(text);
                    body = &after[used..];
                } else {
                    // `]`, or something that is not a table of strings.
                    break;
                }
            }
        }
        if !items.is_empty() {
            found.insert(name.to_owned(), items);
        }
    }
    found
}

/// What the scan made of one argument to `tr`.
#[derive(Debug, PartialEq, Eq)]
enum Argument {
    /// The keys it can be: one for a literal or a string constant, several for a table or for an
    /// `if` or a `match` whose every branch is a literal.
    Keys(Vec<String>),
    /// Something the scan cannot read, as written with its whitespace collapsed.
    Unreadable(String),
}

/// Read one argument: `file` is the constants of the file it is in, `anywhere` those of every
/// file in the drawing crates, for a constant declared in one module and used in another.
fn read_argument(
    arg: &str,
    file: &BTreeMap<String, Vec<String>>,
    anywhere: &BTreeMap<String, Vec<String>>,
) -> Argument {
    let arg = arg.trim();
    let arg = arg.strip_prefix('&').unwrap_or(arg).trim_start();
    if let Some(keys) = expression_keys(arg) {
        return Argument::Keys(keys);
    }
    if !arg.is_empty()
        && constant_name(arg) == arg
        && let Some(items) = file.get(arg).or_else(|| anywhere.get(arg))
    {
        return Argument::Keys(items.clone());
    }
    Argument::Unreadable(arg.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Every call to `tr` or `tr_args` in one file, its argument read. A `tr` that is part of a
/// longer name (`str(`, `attr(`, `.tr(`), a definition (`fn tr(`) and a call in a `//` comment
/// are not calls to it.
fn calls_to_tr(
    src: &str,
    file: &BTreeMap<String, Vec<String>>,
    anywhere: &BTreeMap<String, Vec<String>>,
) -> Vec<Argument> {
    let mut found = Vec::new();
    for call in ["tr(", "tr_args(", "tr_breakable("] {
        let mut from = 0;
        while let Some(at) = src[from..].find(call) {
            let start = from + at;
            from = start + call.len();
            let before = &src[..start];
            if before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
                || before.trim_end().ends_with("fn")
            {
                continue;
            }
            let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
            if line.trim_start().starts_with("//") {
                continue;
            }
            let Some(arg) = first_argument(&src[from..]) else {
                continue;
            };
            found.push(read_argument(arg, file, anywhere));
        }
    }
    found
}

/// Every `.rs` file under `dir`, recursively.
fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The drawing crates' source, file by file.
fn drawing_sources() -> Vec<(PathBuf, String)> {
    sources_of(&DRAWING_CRATES)
}

/// The source of `crates`, relative to this one, file by file.
fn sources_of(crates: &[&str]) -> Vec<(PathBuf, String)> {
    let mut sources = Vec::new();
    for crate_dir in crates {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(crate_dir);
        assert!(
            dir.is_dir(),
            "{}: the audit reads the drawing crates' source and runs from the workspace",
            dir.display()
        );
        let mut files = Vec::new();
        rust_sources(&dir, &mut files);
        files.sort();
        for file in files {
            let src = std::fs::read_to_string(&file)
                .unwrap_or_else(|err| panic!("{}: {err}", file.display()));
            sources.push((file, src));
        }
    }
    sources
}

/// What the drawing crates pass to `tr`.
struct Scan {
    /// The keys read off the source, the band tooltip table's included.
    keys: BTreeSet<String>,
    /// The arguments that could not be read, each with the files it is written in.
    unreadable: BTreeMap<String, BTreeSet<String>>,
}

fn scan() -> Scan {
    let drawing = drawing_sources();
    let drawing_files = drawing.len();
    let mut sources = drawing;
    sources.extend(sources_of(&TRANSLATING_CRATES));
    let per_file: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(index, (_, src))| {
            let mut consts = constants(src);
            if index >= drawing_files {
                // A translating crate's tables are not interface text (see TRANSLATING_CRATES).
                consts.retain(|_, items| items.len() == 1);
            }
            consts
        })
        .collect();
    let mut anywhere = BTreeMap::new();
    for consts in &per_file {
        for (name, items) in consts {
            anywhere
                .entry(name.clone())
                .or_insert_with(Vec::new)
                .extend(items.iter().cloned());
        }
    }

    let mut keys = BTreeSet::new();
    let mut unreadable: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut tables_seen = 0;
    for ((path, src), consts) in sources.iter().zip(&per_file) {
        for items in consts.values().filter(|items| items.len() > 1) {
            tables_seen += 1;
            keys.extend(items.iter().cloned());
        }
        for argument in calls_to_tr(src, consts, &anywhere) {
            match argument {
                Argument::Keys(found) => keys.extend(found),
                Argument::Unreadable(arg) => {
                    let file = path
                        .components()
                        .rev()
                        .take(3)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<PathBuf>();
                    unreadable
                        .entry(arg)
                        .or_default()
                        .insert(file.display().to_string());
                }
            }
        }
    }
    assert_eq!(
        tables_seen, 1,
        "the drawing crates declare one string table, the band tooltips; a second one needs a \
         look before its strings are taken as translation keys"
    );
    Scan { keys, unreadable }
}

/// Every label a core enum hands to `tr`. These never appear as a literal in the drawing crates
/// — the interface writes `tr(level.label())` — so the scan cannot see them.
fn core_labels() -> BTreeSet<&'static str> {
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    keys.extend(DenoiseLevel::ALL.iter().map(|v| v.label()));
    keys.extend(DenoiseChannelMode::ALL.iter().map(|v| v.label()));
    keys.extend(DeEsserMode::ALL.iter().map(|v| v.label()));
    keys.extend(DereverbLevel::ALL.iter().map(|v| v.label()));
    keys.extend(EchoListening::ALL.iter().map(|v| v.label()));
    keys.extend(NoiseSuppressionOverride::ALL.iter().map(|v| v.label()));
    keys.extend(DenoiseChannelsOverride::ALL.iter().map(|v| v.label()));
    keys.extend(DeviceDirection::ALL.iter().map(|v| v.label()));
    keys.extend(Effect::ALL.iter().map(|e| e.label()));
    keys.extend(Effect::ALL.iter().map(|e| e.tooltip()));
    keys.extend(WindowsParity::ALL.iter().map(|level| level.label()));
    keys.extend(WindowsParity::ALL.iter().map(|level| level.hint()));
    keys.extend(SpeedMode::ALL.iter().map(|mode| mode.label()));
    keys.extend(PageAction::ALL.iter().map(|action| action.label()));
    keys.extend(
        ReverbAlgorithm::ALL
            .iter()
            .map(|algorithm| algorithm.label()),
    );
    keys.extend(Entry::ALL.iter().map(|entry| entry.label()));
    keys.extend(Reason::ALL.iter().map(|reason| reason.label()));
    keys.extend(InputEntry::ALL.iter().map(|entry| entry.label()));
    keys.extend(InputReason::ALL.iter().map(|reason| reason.label()));
    keys
}

/// Every string the drawing crates pass to `tr`: what the scan reads, what [`INDIRECT_CALLS`]
/// says the unreadable arguments carry, and the core enums' labels.
fn interface_keys() -> BTreeSet<String> {
    let mut keys = scan().keys;
    keys.extend(
        INDIRECT_CALLS
            .iter()
            .flat_map(|(_, strings)| strings.iter().map(|s| (*s).to_owned())),
    );
    keys.extend(core_labels().into_iter().map(str::to_owned));
    keys
}

// ---------------------------------------------------------------------------------------------
// Checking the tables
// ---------------------------------------------------------------------------------------------

/// One language's table as the audit reads it: each key with its translation.
struct Table {
    code: String,
    entries: BTreeMap<String, String>,
}

impl Table {
    /// The language code the table is for.
    fn code(&self) -> &str {
        &self.code
    }

    /// The translation of `key`, if there is one.
    fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }
}

impl From<&Catalogue> for Table {
    fn from(catalogue: &Catalogue) -> Self {
        Self {
            code: catalogue.code().to_owned(),
            entries: catalogue
                .keys()
                .map(|key| {
                    (
                        key.to_owned(),
                        catalogue.get(key).unwrap_or_default().to_owned(),
                    )
                })
                .collect(),
        }
    }
}

/// Every language's table as the app builds it at run time.
fn tables() -> Vec<Table> {
    LANGUAGES[1..]
        .iter()
        .map(|language| Table::from(&Catalogue::for_language(language)))
        .collect()
}

/// The `language: key` pairs among `keys` that a table lacks, translates as nothing, or
/// translates without the key's `%s` placeholders — the last being the one a translator can
/// break without noticing, and the one `tr_args` cannot recover from.
fn untranslated<'a>(tables: &[Table], keys: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut problems = Vec::new();
    for key in keys {
        for table in tables {
            let code = table.code();
            match table.get(key) {
                None => problems.push(format!("{code}: {key:?} has no translation")),
                Some(value) if value.trim().is_empty() => {
                    problems.push(format!("{code}: {key:?} is translated as nothing"));
                }
                Some(value) if value.matches("%s").count() != key.matches("%s").count() => {
                    problems.push(format!("{code}: {key:?} loses a placeholder in {value:?}"));
                }
                Some(_) => {}
            }
        }
    }
    problems
}

fn assert_all_translated(what: &str, problems: &[String]) {
    assert!(
        problems.is_empty(),
        "{} {what} untranslated:\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
}

// ---------------------------------------------------------------------------------------------
// The audit
// ---------------------------------------------------------------------------------------------

#[test]
fn every_string_the_interface_passes_to_tr_is_translated_in_every_language() {
    let keys = interface_keys();
    let problems = untranslated(&tables(), keys.iter().map(String::as_str));
    assert_all_translated("interface strings", &problems);
}

#[test]
fn the_audio_engines_warning_about_one_headset_on_both_lanes_is_among_the_keys_audited() {
    // Translated on the audio thread (`crossfx-audio`, `ONE_HEADSET_ON_BOTH_LANES`) and shown by
    // the window as it arrives: a crate that draws nothing, which the scan reads for its calls to
    // `tr` all the same, or the warning would reach twenty-eight languages in English unnoticed.
    let keys = scan().keys;
    assert!(
        keys.iter()
            .any(|key| key
                .starts_with("Using this headset's microphone switches it to call quality")),
        "the scan does not see the audio crate's call to tr"
    );
    assert!(
        !keys.contains("crossfx_sink"),
        "a node name from the audio crate's tables is not a key"
    );
}

#[test]
fn the_audio_engines_warning_about_too_many_application_presets_is_among_the_keys_audited() {
    // Formatted on the audio thread (`crossfx-audio`, `TOO_MANY_APPLICATION_PRESETS`, through
    // `tr_args`) when an application's preset cannot get a route of its own, and shown by the
    // window as it arrives: its key has two placeholders — the application, then the most
    // presets a lane runs for applications — which every translation has to keep.
    let keys = scan().keys;
    let key = "%s stays on CrossFX's preset: at most %s application presets can run at once";
    assert!(
        keys.contains(key),
        "the scan does not see the audio crate's call to tr_args"
    );
    assert_all_translated(
        "application preset warnings",
        &untranslated(&tables(), [key]),
    );
}

#[test]
fn the_windows_engines_warning_about_the_original_fxsound_is_among_the_keys_audited() {
    // Translated on the Windows audio thread (`crossfx-audio`, `wasapi`, `ORIGINAL_FXSOUND_RUNNING`)
    // while FxSound LLC's own FxSound runs, and shown by the window as it arrives. The source is
    // read wherever the audit runs, so a Linux build checks the Windows engine's text too.
    let keys = scan().keys;
    let key = "The original FxSound is running and is using the virtual device: quit it so that \
               CrossFX can process the sound";
    assert!(
        keys.contains(key),
        "the scan does not see the Windows engine's call to tr"
    );
    assert_all_translated("original FxSound warnings", &untranslated(&tables(), [key]));
}

#[test]
fn the_apo_original_warning_a1_and_calls_notice_a10_are_among_the_keys_audited() {
    let keys = scan().keys;
    let a1 = "The original FxSound is running and already processes the sound. CrossFX has paused \
              its effect so the sound is not processed twice.";
    let a10 = "In APO mode calls are processed too. For calls on speakers, turn on CrossFX's \
               microphone processing.";
    assert!(keys.contains(a1), "the scan sees the audio crate's A1 call");
    assert!(keys.contains(a10), "the scan sees the app's A10 call");
    assert_all_translated(
        "APO notices A1 and A10",
        &untranslated(&tables(), [a1, a10]),
    );
}

#[test]
fn every_argument_the_scan_cannot_read_is_listed_with_its_strings() {
    // A `tr(name)` whose `name` the scan cannot follow is a string no test looks at, which is the
    // hole the 0.3.0 microphone strings fell through. So the list is exact both ways: a new one
    // fails here until it is listed with what it carries, and a listed one that is gone goes.
    let scan = scan();
    let listed: BTreeSet<&str> = INDIRECT_CALLS.iter().map(|(arg, _)| *arg).collect();
    let unlisted: Vec<String> = scan
        .unreadable
        .iter()
        .filter(|(arg, _)| !listed.contains(arg.as_str()))
        .map(|(arg, files)| format!("tr({arg}) in {files:?}"))
        .collect();
    assert!(
        unlisted.is_empty(),
        "the scan cannot read these; add each to INDIRECT_CALLS with the strings it can carry, \
         or pass `tr` a literal:\n  {}",
        unlisted.join("\n  ")
    );
    let gone: Vec<&&str> = listed
        .iter()
        .filter(|arg| !scan.unreadable.contains_key(**arg))
        .collect();
    assert!(
        gone.is_empty(),
        "listed in INDIRECT_CALLS, no longer written: {gone:?}"
    );
}

#[test]
fn every_string_an_indirect_call_is_listed_with_is_still_written_in_the_interface() {
    // The other half of keeping the list honest: a label renamed at its source and not here
    // would leave the audit checking the old word. A constant counts by what it reads as: a long
    // one is written over several lines, and its words are not in the source in one piece.
    let sources = drawing_sources();
    let consts: BTreeSet<String> = (sources.iter())
        .flat_map(|(_, src)| constants(src).into_values().flatten())
        .collect();
    let sources: String = sources.into_iter().map(|(_, src)| src).collect();
    for (arg, strings) in INDIRECT_CALLS {
        for string in *strings {
            let written = consts.contains(*string) || sources.contains(&format!("{string:?}"));
            assert!(
                written,
                "tr({arg}): {string:?} is not written anywhere in the drawing crates"
            );
        }
    }
}

#[test]
fn the_scan_sees_literals_constants_tables_branches_and_continued_lines() {
    // An audit that had gone blind would pass, which is the one way it must not fail. Each of
    // these reaches `tr` by a different route through the source.
    let keys = scan().keys;
    assert!(keys.len() >= 120, "only {} keys found", keys.len());
    for (route, key) in [
        ("a literal", "Settings"),
        (
            "a literal continued over a line break",
            "CrossFX is still running, but this session has no tray icon.\nRun 'crossfx --show' \
             to bring the window back.",
        ),
        ("a constant", "Not used on a microphone"),
        (
            "a constant declared on the line after its name",
            "Keyboard shortcuts",
        ),
        (
            "a table entry with escaped quotes",
            "Super-low Bass. Increase this for more rumble and \"thump\", decrease if there's \
             too much boominess.",
        ),
        (
            "a constant with line breaks in it",
            "This wheel allows you to adjust which frequencies this EQ band is affecting\nup or \
             down to target different frequencies/pitches. The EQ slider above\ncontrols the \
             volume of this EQ band. Increase or decrease to boost or cut\na portion of your \
             audio's frequencies, without modifying the rest of your sound.",
        ),
        ("a name handed to a meter", "unavailable at this rate"),
        ("one branch of an `if`", "on"),
        ("the other branch of an `if`", "off"),
        ("an arm of a `match`", "Enter new preset name"),
        (
            "the key of a `tr_args` on a line of its own",
            "CrossFX is %s.",
        ),
        ("a stage of the readout strip", "Compressor"),
        (
            "a line of the calibration dialog",
            "Speak loudly for 2 seconds",
        ),
    ] {
        assert!(keys.contains(key), "{route}: {key:?} was not gathered");
    }
    // And a string that is only mentioned, never passed to `tr`, is not mistaken for a key.
    assert!(!keys.contains("instance.sock"));
    assert!(!keys.contains("Gilroy-Regular"));
}

#[test]
fn every_label_a_core_enum_hands_to_tr_is_translated_in_every_language() {
    let keys = core_labels();
    // The four levels, three channel modes, two de-esser modes, `Preset`, two directions, and
    // the five effects twice: the level and override enums share their words, deliberately.
    assert!(keys.len() >= 22, "only {} labels found", keys.len());
    let problems = untranslated(&tables(), keys.iter().copied());
    assert_all_translated("labels", &problems);
}

#[test]
fn every_string_a_port_table_carries_is_one_the_interface_asks_for() {
    // A translation nothing asks for is one that twenty-nine files keep up for nothing, and
    // usually the sign of a string renamed in the source and not in the tables: 0.3.0's
    // lower-case `voice` outlived the readout that showed it.
    let asked = interface_keys();
    let mut stale = BTreeSet::new();
    for language in &LANGUAGES[1..] {
        let keys: BTreeSet<String> = language
            .port_catalogue()
            .keys()
            .map(str::to_owned)
            .collect();
        for key in keys {
            if !asked.contains(&key) {
                stale.insert(format!("{}: {key:?}", language.code));
            }
        }
    }
    assert!(
        stale.is_empty(),
        "{} port translations of strings the interface no longer passes to tr:\n  {}",
        stale.len(),
        stale.into_iter().collect::<Vec<_>>().join("\n  ")
    );
}

#[test]
fn every_port_table_adds_the_same_strings() {
    // The strings the original never had are added to all twenty-nine tables at once; only a
    // repair of an original string is particular to the table it repairs — under the key the
    // original's table gives it or the one the interface reads it by (`RENAMED_ORIGINALS`).
    let original: BTreeSet<String> = LANGUAGES[1..]
        .iter()
        .flat_map(|language| {
            let (embedded, derived) =
                (language.embedded_catalogue(), language.original_catalogue());
            embedded
                .keys()
                .chain(derived.keys())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    let ports: Vec<(&str, Catalogue)> = LANGUAGES[1..]
        .iter()
        .map(|language| (language.code, language.port_catalogue()))
        .collect();
    let added: BTreeSet<&str> = ports
        .iter()
        .flat_map(|(_, port)| port.keys())
        .filter(|key| !original.contains(*key))
        .collect();
    assert!(added.len() >= 60, "only {} added strings", added.len());
    let mut missing = Vec::new();
    for key in &added {
        for (code, port) in &ports {
            if port.get(key).is_none() {
                missing.push(format!("{code}: {key:?}"));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn no_port_translation_has_question_marks_where_other_characters_were_lost() {
    // A broken encoding replaced non-ASCII letters with literal `?` (for example `ne mo?e`
    // or `????`). A question mark belongs only where the English key itself asks a question,
    // and two or more in a row are never a real translation.
    let mut broken = Vec::new();
    for language in &LANGUAGES[1..] {
        let port = language.port_catalogue();
        for key in port.keys() {
            let value = port.get(key).unwrap_or_default();
            if (!key.contains('?') && value.contains('?')) || value.contains("??") {
                broken.push(format!("{}: {key:?} = {value:?}", language.code));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "question marks replacing characters in port tables:\n  {}",
        broken.join("\n  ")
    );
}

/// Whether `letter` belongs to the writing of the language `code`, besides the Latin letters that
/// names (CrossFX, Windows, APO) keep in every language.
fn is_of_the_languages_writing(code: &str, letter: char) -> bool {
    let latin =
        matches!(letter, 'A'..='Z' | 'a'..='z' | '\u{aa}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}');
    let han = matches!(letter, '\u{3005}'..='\u{3007}' | '\u{3400}'..='\u{9fff}');
    latin
        || match code {
            "bg" | "ru" | "ua" => matches!(letter, '\u{400}'..='\u{45f}' | '\u{490}' | '\u{491}'),
            "ar" | "fa" => matches!(letter, '\u{600}'..='\u{6ff}'),
            "th" => matches!(letter, '\u{e00}'..='\u{e7f}'),
            "ja" => han || matches!(letter, '\u{3040}'..='\u{30ff}'),
            "ko" => matches!(letter, '\u{ac00}'..='\u{d7a3}'),
            "zh-CN" | "zh-TW" => han,
            _ => false,
        }
}

#[test]
fn every_port_table_is_written_in_its_own_languages_letters() {
    // Thirty-nine strings of the Bosnian table (`ba`) were Bashkir, in Cyrillic, up to 1.2.2, and
    // one of the Thai table held an Arabic word. Nothing noticed: they were there and not empty.
    let mut foreign = Vec::new();
    for language in &LANGUAGES[1..] {
        let port = language.port_catalogue();
        for key in port.keys() {
            let value = port.get(key).unwrap_or_default();
            if let Some(letter) = value.chars().find(|&letter| {
                letter.is_alphabetic() && !is_of_the_languages_writing(language.code, letter)
            }) {
                foreign.push(format!("{}: {letter:?} in {value:?}", language.code));
            }
        }
    }
    assert!(
        foreign.is_empty(),
        "{} strings in other letters:\n  {}",
        foreign.len(),
        foreign.join("\n  ")
    );
}

/// The labels an English sentence sends the reader to: every step of each `Settings > …` that is
/// CrossFX's own (not Windows') and a string of the interface, and a button named in quotes.
fn labels_named_in<'a>(key: &'a str, labels: &BTreeSet<&'a str>) -> Vec<&'a str> {
    let mut named = Vec::new();
    for (at, _) in key.match_indices("Settings > ") {
        if key[..at].ends_with("Windows ") {
            continue;
        }
        for step in key[at..].split(" > ") {
            // The last step runs on into the sentence: the longest label it begins with.
            let label = labels
                .iter()
                .filter(|label| {
                    step.strip_prefix(**label).is_some_and(|rest| {
                        rest.chars()
                            .next()
                            .is_none_or(|next| !next.is_alphanumeric())
                    })
                })
                .max_by_key(|label| label.len());
            match label {
                Some(label) => named.push(*label),
                None => break,
            }
            if label.is_none_or(|label| label.len() < step.len()) {
                break;
            }
        }
    }
    if key.contains("“Install driver”") {
        named.push("Install driver");
    }
    named
}

#[test]
fn a_sentence_names_the_settings_and_buttons_as_they_are_labelled_in_every_language() {
    // Up to 1.2.2 the hints of nine languages sent the reader to a "Settings" or a page the menu
    // calls something else, and those of six to a button "Install driver" under another name.
    // `{-}` is where a label may be broken.
    let plain = |text: &str| text.replace("{-}", "").to_lowercase();
    let mut problems = Vec::new();
    let mut checked = 0;
    for table in &tables() {
        let labels: BTreeSet<&str> = table
            .entries
            .keys()
            .map(String::as_str)
            .filter(|key| key.len() > 2 && !key.ends_with(':'))
            .collect();
        for (key, value) in &table.entries {
            for label in labels_named_in(key, &labels) {
                checked += 1;
                let own = table.get(label).unwrap_or_default();
                if !plain(value).contains(&plain(own.trim_end_matches('…'))) {
                    problems.push(format!(
                        "{}: {label:?} is {own:?}, not so in {value:?}",
                        table.code()
                    ));
                }
            }
        }
    }
    assert!(
        checked > 29 * 20,
        "only {checked} labels found in the sentences"
    );
    assert!(
        problems.is_empty(),
        "{} sentences name a label otherwise:\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
}

#[test]
fn a_string_that_ends_in_a_space_keeps_the_space_in_every_language() {
    // `"Output: "` and `"Preset: "` are followed by a name — in the tray tooltip and in the
    // desktop notifications — and eleven of the original's tables drop the space, which glued
    // German into "Ausgabe:Lautsprecher". A CJK full-width colon carries its own spacing.
    let keys: Vec<String> = interface_keys()
        .into_iter()
        .filter(|key| key.ends_with(' '))
        .collect();
    assert!(
        keys.iter().any(|key| key == "Output: ") && keys.iter().any(|key| key == "Preset: "),
        "{keys:?}"
    );
    let mut glued = Vec::new();
    for table in tables() {
        for key in &keys {
            if let Some(value) = table.get(key)
                && !(value.ends_with(char::is_whitespace) || value.ends_with('：'))
            {
                glued.push(format!("{}: {key:?} = {value:?}", table.code()));
            }
        }
    }
    assert!(glued.is_empty(), "{}", glued.join("\n"));
}

/// Strings some language writes exactly as English does: audio terms its engineers borrow
/// (`Gate`, `De-esser`, `Mono`), words the two languages share (Dutch `Help`, Spanish `No`,
/// Romanian `General`, the German, French and Spanish `Balance`, the Spanish, Portuguese and
/// Romanian `Experimental`, the French, Dutch and Portuguese `Interface`, the Dutch `CrossFX is
/// %s.`, the speed mode `Normal` in German, French, Spanish, Swedish, Turkish and others), and
/// the effect names the Polish original keeps as the original's own. Any other string a table
/// translates as itself is a string nobody translated.
const SPELLED_AS_IN_ENGLISH: &[&str] = &[
    // The speed modes' number formats (item 3.10): a rate and a percentage where the language
    // writes them as English does.
    "%s%",
    "%s.%s×",
    // The sound mode's entry 1 (item 3.5): Windows' own term, written so in every language.
    "APO",
    // Windows' own feature name on the microphone (1.2.1 Audio input tab), written so everywhere.
    "Voice Clarity",
    "Ambience",
    "Applications",
    "Audio",
    "Balance",
    "Bass Boost",
    "Browser",
    "Clarity",
    "Clipping",
    "Compressor",
    "CrossFX is %s.",
    "De-esser",
    "Dynamic Boost",
    "Echo",
    "Experimental",
    "Export",
    "Filter Q",
    "Gate",
    "Gate %s",
    "General",
    "Help",
    "Import",
    "Independent",
    "Interface",
    "Menu",
    "Microphone",
    "Mono",
    "No",
    "Normal",
    "OK",
    "Preset",
    "Preset: ",
    "Reverb",
    "Start",
    "Surround Sound",
    "Version",
    // The sound mode selector (item 3.5, S2): the Windows version the panel names.
    "Windows 10",
    // The selector's Details button and the driver dialog's heading (item 3.5, S4): "Details" is
    // the German and Dutch word too, and "Licences" is spelled so in French.
    "Details…",
    "Licences",
    // The channel check's channel names (1.1.4): "Subwoofer" is the word nearly every language
    // uses for the speaker, and "Centre" is spelled so in French.
    "Subwoofer",
    "Centre",
    // The subwoofer alignment's button and the browser badge's words (1.3.0): "Sites" is the
    // French, Dutch and Portuguese word too, and "Options" the French one.
    "Subwoofer…",
    "Sites",
    "Options…",
    // The tuning by ear (1.3.5): "Sweep" is the audio word in several languages, "Bass" the
    // Norwegian and Indonesian one too, and "Treble" the Indonesian one.
    "Sweep",
    "Sweep…",
    "Bass",
    "Treble",
];

#[test]
fn no_table_leaves_a_string_in_english_unless_the_language_spells_it_so() {
    // `untranslated` cannot see this one: a value that *is* the key is present and not empty.
    // The original's Croatian table did it to "on" and "off", which the readout strip and the tray
    // show, and a port entry copied from its key as a placeholder would do it again.
    let keys = interface_keys();
    let tables = tables();
    let mut english = Vec::new();
    for table in &tables {
        for key in &keys {
            if table.get(key) == Some(key.as_str())
                && !SPELLED_AS_IN_ENGLISH.contains(&key.as_str())
            {
                english.push(format!("{}: {key:?}", table.code()));
            }
        }
    }
    assert!(english.is_empty(), "{}", english.join("\n"));
    // The list is not a way round the check: every word on it is spelled so somewhere.
    for word in SPELLED_AS_IN_ENGLISH {
        assert!(
            tables.iter().any(|table| table.get(word) == Some(*word)),
            "{word:?} is translated in every table; it need not be listed"
        );
    }
}

#[test]
fn the_level_labels_do_not_borrow_the_theme_switchs_word() {
    // `"Light"` names the light theme in every one of the original's tables, and a key has one
    // translation per language: had the level kept the same key, German would have called a gentle
    // noise floor "Hell" and Russian "Светлая". The level's word is its own, so the two translate
    // apart.
    let de = Catalogue::for_language(crossfx_core::i18n::language("de").expect("German"));
    assert_eq!(de.code(), "de");
    let theme = de.get("Light").expect("the theme's word");
    for label in [
        DenoiseLevel::Light.label(),
        DereverbLevel::Light.label(),
        NoiseSuppressionOverride::Light.label(),
    ] {
        let level = de.get(label).expect("the level's word");
        assert_ne!(level, theme, "{label:?} shares the theme's translation");
    }
    // The socket and D-Bus spelling is untouched by the label.
    assert_eq!(DenoiseLevel::Light.key(), "light");
    assert_eq!(DenoiseLevel::from_key("light"), Some(DenoiseLevel::Light));
}

/// Strings the interface shows side by side, or that name two different things, and so must not
/// read alike in any language. Each group is checked pair by pair.
const TOLD_APART: &[(&str, &[&str])] = &[
    // Settings ▸ General's hotkey list, one line per command.
    (
        "the hotkey list",
        &[
            "Turn CrossFX On/Off",
            "Open/Close CrossFX",
            "Use Next Preset",
            "Use Previous Preset",
            "Change Playback Device",
            "Use Next Speed Mode",
        ],
    ),
    // The tray menu (`tray.rs`), top level.
    (
        "the tray menu",
        &[
            "Open",
            "Turn Off",
            "Turn On",
            "Output Presets",
            "Input Presets",
            "Playback Device Select",
            "Recording Device Select",
            "Settings",
            "Theme",
            "Exit",
            // The speed modes' submenu (item 3.10).
            "Speed mode",
        ],
    ),
    // The channel check's channel buttons (1.1.4): a mix-up of two channel names would send the
    // listener to the wrong speaker.
    (
        "the channel check's channel names",
        &[
            "Front left",
            "Front right",
            "Centre",
            "Subwoofer",
            "Side left",
            "Side right",
            "Rear left",
            "Rear right",
            "Rear centre",
            "Front left of centre",
            "Front right of centre",
            "Top centre",
        ],
    ),
    // The answers of the channel check's pages (1.1.4).
    (
        "the channel check's answers",
        &[
            "On the left",
            "On the right",
            "In the middle",
            "I hear nothing",
            "First",
            "Second",
            "No difference",
        ],
    ),
    (
        "the channel check's listening choices",
        &[
            "Headphones",
            "Separate speakers",
            "Speakers in a laptop or monitor",
        ],
    ),
    (
        "the polarity page's buttons",
        &[
            "Without the correction",
            "With the correction",
            "Use the correction",
        ],
    ),
];

#[test]
fn no_table_gives_two_strings_shown_side_by_side_the_same_words() {
    // The original's Simplified and Traditional Chinese tables said "turn on/off" for both the
    // power and the window in the hotkey list; the port tables repair both, and this keeps any
    // table from doing it again.
    let tables = tables();
    let mut alike = Vec::new();
    for (what, keys) in TOLD_APART {
        for table in &tables {
            for (i, a) in keys.iter().enumerate() {
                for b in &keys[i + 1..] {
                    let (ta, tb) = (table.get(a).unwrap_or(a), table.get(b).unwrap_or(b));
                    if ta.trim() == tb.trim() {
                        alike.push(format!(
                            "{}: {what}: {a:?} and {b:?} both read {ta:?}",
                            table.code()
                        ));
                    }
                }
            }
        }
    }
    assert!(alike.is_empty(), "{}", alike.join("\n"));
}

#[test]
fn a_placeholder_dropped_by_a_translation_is_reported() {
    // The check `untranslated` makes, on a table built by hand, so that a real table passing it
    // means something.
    // An empty translation is no translation, as JUCE reads one (0.4.0 audit #50); one of spaces
    // alone is kept, and is nothing to read.
    let table = Catalogue::parse(
        "xx",
        "\"Could not load %s\" = \"Konnte nicht laden\"\n\"Fine %s\" = \"Gut %s\"\n\
         \"Blank\" = \"  \"\n\"Empty\" = \"\"\n",
    );
    let problems = untranslated(
        &[Table::from(&table)],
        ["Could not load %s", "Fine %s", "Blank", "Empty", "Absent"],
    );
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems[0].contains("loses a placeholder"), "{problems:?}");
    assert!(
        problems[1].contains("translated as nothing"),
        "{problems:?}"
    );
    assert!(problems[2].contains("has no translation"), "{problems:?}");
    assert!(problems[3].contains("has no translation"), "{problems:?}");
}

// ---------------------------------------------------------------------------------------------
// The program's name and the original's
// ---------------------------------------------------------------------------------------------

/// The names a translation may carry only where its key does: CrossFX's, and the original's.
const NAMES: [&str; 2] = ["CrossFX", "FxSound"];

/// crossfx-ui's `GILROY_EXPLAINED`: the font the original FxSound is set in, which CrossFX cannot
/// include.
const GILROY_EXPLAINED: &str = "Gilroy, the font of the original FxSound, is Radomir Tinkov's \
                                commercial typeface, so CrossFX cannot include it. You can buy a \
                                licence and add its files here.";

/// Every string the interface asks for that names FxSound, each of them meaning the original
/// FxSound by FxSound LLC: the font it is set in ([`GILROY_EXPLAINED`]), the mode named after it
/// (crossfx-ui's `LIKE_ORIGINAL_TITLE`) and the original running (crossfx-audio's
/// `ORIGINAL_FXSOUND_RUNNING`). Any other string that says FxSound calls CrossFX by its old name.
const MEAN_THE_ORIGINAL: &[&str] = &[
    GILROY_EXPLAINED,
    "Like the original FxSound LLC",
    // The calibration of speakers and headphones is off in that mode (AGENTS.md 3.13,
    // `crossfx-ui/src/dialogs/output_calibration.rs`).
    "The calibration is off while \"Like the original FxSound LLC\" includes the sound.",
    // The speed modes' reverb cannot sound beside it (item 3.10, `crossfx-ui/src/speed.rs`).
    "Reverb unavailable: the original FxSound is running",
    "The original FxSound is running and is using the virtual device: quit it so that CrossFX can \
     process the sound",
    // A1: the original FxSound running in APO mode (rev 4 R4-D40/D42). The APO's own effect is
    // paused so the sound the original processes is not processed twice.
    "The original FxSound is running and already processes the sound. CrossFX has paused its \
     effect so the sound is not processed twice.",
    // FxSound LLC's driver, by the sound mode's entries 3 and 4, their reasons and notice E3
    // (item 3.5, `crossfx-ui/src/modes.rs`): the driver is FxSound's, whoever installed it.
    "FxSound driver (installed by CrossFX)",
    "FxSound driver (installed separately)",
    "Not installed beside the original FxSound",
    "Removed, perhaps with the original FxSound",
    "No FxSound driver from another program",
    "Another program's FxSound driver is present",
    "Another program's FxSound driver is installed. CrossFX does not install its own driver \
     beside it. Use “%s” if it works, or remove that program's driver.",
    "No playback device: add the FxSound driver",
    // FxSound LLC's driver and the original FxSound in the driver's notices N4–N6, N8 and the
    // status words (item 3.4, W7, `crossfx-ui/src/modes.rs`).
    "The FxSound driver is not installed. Run CrossFX's setup program (or change the .msi installation) and choose the FxSound driver, or choose another audio mode.",
    "The FxSound driver CrossFX installed is gone, perhaps removed with the original FxSound. Run CrossFX's setup program and choose the FxSound driver, or choose another audio mode.",
    "The FxSound driver installed by CrossFX's setup did not start after the restart. Run CrossFX's setup program again (or change the .msi installation) and choose the FxSound driver, or choose another audio mode.",
    "The FxSound driver's device is disabled in Device Manager.",
    "The FxSound driver's device is disabled in Sound settings.",
    "The FxSound driver is installed but not working (code %s).",
    "The FxSound driver is installed but has no playback device.",
    "The FxSound driver installed by another program is not working or is disabled. CrossFX does not change another program's device.",
    // N6 as one text, the hint naming the original (fix round 1 of wave 4, pb1).
    "%s. To keep the original FxSound from starting with Windows, turn that off in its own settings.",
    "Another program uses the FxSound driver's device and processes its sound, so CrossFX has stepped aside.",
    "Waiting: the original FxSound is running",
    // The selector's panel (item 3.5, S2): the original FxSound by FxSound LLC. Entry 1's 1.2.0
    // Details dialog no longer names FxSound.
    "The original FxSound",
    // The driver entries' values, long forms, remedies and Details dialog (item 3.4, W6,
    // `crossfx-ui/src/modes.rs`): FxSound LLC's driver, whoever installed it, and the original.
    "FxSound LLC's driver, from setup",
    "FxSound LLC's signed driver, unmodified, installed by CrossFX's setup.exe or .msi",
    "FxSound driver from another program",
    "An FxSound LLC driver installed by another program, such as the original FxSound",
    "FxSound device, while processing",
    "The FxSound device while CrossFX processes, given back when it stops",
    "CrossFX's setup does not install the driver while the original FxSound is installed, and never removes a driver while the original FxSound is installed",
    "Often the original FxSound's own device; CrossFX steps aside while it runs",
    "FxSound driver",
    "By FxSound LLC, unmodified. CrossFX is not affiliated with FxSound LLC.",
    "Installed by another program. CrossFX is not affiliated with FxSound LLC.",
    "Source as published by FxSound LLC (fxsound-driver v14.1.0.0, commit 2771cd28), at the address below. The shipped binary was built by FxSound LLC in 2021 and predates that tag.",
    "CrossFX does not install the driver while the original FxSound is installed. Use “%s”, which runs on the original's device, or uninstall the original FxSound and run CrossFX's setup again.",
    "CrossFX's setup does not install the FxSound driver on Windows for ARM64 in this version. Use a virtual cable.",
    "CrossFX's setup was run without the driver. Run it again and tick the option that installs the FxSound Audio Enhancer driver.",
    "Open Windows Settings > Apps, choose CrossFX, click Modify and select the FxSound Audio Enhancer driver.",
    "The installer of this version of CrossFX carries no FxSound driver; a later release may. Until then, use a virtual cable.",
    "The .zip carries no driver. Install CrossFX with its setup program or .msi, and choose the FxSound driver.",
    "Run CrossFX's setup program again and choose the FxSound driver to install it again.",
    "To install the driver again, change CrossFX's installation twice (Windows Settings > Apps > CrossFX > Modify): first clear the FxSound driver, then select it again. Or uninstall CrossFX and install the .msi again.",
    "Restart Windows to finish installing the FxSound driver.",
    "Open Device Manager, find the FxSound device under “Sound, video and game controllers”, right-click it and choose Enable device.",
    "Open Sound settings > More sound settings, right-click an empty place on the Playback tab, choose Show Disabled Devices, then right-click the FxSound device and choose Enable.",
    "Windows reports problem code %s for the FxSound device. Open Device Manager, double-click the device and read its status there.",
    "No FxSound driver from another program is installed. To get one, run CrossFX's setup program and choose the FxSound driver; it then appears as “%s”.",
    "No FxSound driver from another program is installed. To get one, change the .msi installation (Windows Settings > Apps > CrossFX > Modify) and select the FxSound driver; it then appears as “%s”.",
    // The edition-aware and entry-3-aware remedies and N4's .msi variant (fix round 1 of wave 4,
    // pb5, pb6, pb10, pc4).
    "The FxSound driver CrossFX installed is gone, perhaps removed with the original FxSound. To install it again, change CrossFX's installation twice: clear the FxSound driver, then select it again. Or choose another audio mode.",
    "CrossFX does not install the driver while the original FxSound is installed. Use “%s”, which runs on the original's device, or uninstall the original FxSound, then change CrossFX's installation (Windows Settings > Apps > CrossFX > Modify) and select the FxSound driver.",
    "No FxSound driver from another program is installed. The FxSound driver CrossFX installed is the entry “%s”.",
    "No FxSound driver from another program is installed, and CrossFX's setup cannot install one here. Use a virtual cable.",
    // The driver's actions, confirmations, notices and offer (1.2.0, `crossfx-ui/src/state.rs`
    // `INSTALL_DRIVER_NOTE` and `modes.rs` DRIVER_*): FxSound LLC's driver and the original.
    "Installs the FxSound driver that CrossFX's setup carries. Windows asks for administrator permission.",
    "Removes the FxSound driver installed by CrossFX. Drivers from other programs are not touched.",
    "Remove the FxSound driver installed by CrossFX?",
    "Another program has installed a driver on CrossFX's device. Remove the device anyway? Choose No to leave it in place.",
    "Install the FxSound driver that CrossFX's setup carries? Windows asks for administrator permission.",
    "No FxSound driver is installed now. CrossFX can install the FxSound driver that its setup carries.",
    "The FxSound driver is not installed. Choose “Install driver” to install it, or choose another audio mode.",
    "The FxSound driver CrossFX installed is gone, perhaps removed with the original FxSound. Choose “Install driver” to install it again, or choose another audio mode.",
    "The FxSound driver installed by CrossFX's setup did not start after the restart. Choose “Install driver” to install it again, or choose another audio mode.",
    "Choose “Install driver” to try installing the FxSound driver again. CrossFX's README explains the code.",
    "Choose “Install driver” to install the FxSound Audio Enhancer driver CrossFX's setup carries.",
    "Choose “Install driver” to install the FxSound Audio Enhancer driver without changing the .msi installation.",
    "Choose “Install driver” to install the FxSound driver again.",
    "No FxSound driver from another program is installed. Choose “Install driver” to install the FxSound driver CrossFX's setup carries; it then appears as “%s”.",
    "CrossFX is running in another user's session, so the FxSound driver was left in place. Nothing was removed.",
    "The FxSound driver's device is disabled in Device Manager, so CrossFX left it as it is.",
    "The FxSound driver is not available on this computer's architecture. Nothing was changed.",
    "A file of the FxSound driver package is missing or damaged, so the driver was not installed.",
    "The FxSound driver could not be installed: the driver helper failed and left nothing changed.",
    "The FxSound driver could not be removed: the driver helper failed and left the driver in place.",
    "Changing the FxSound driver failed, and undoing the change did not finish. Run the same action again to complete the undo.",
    "CrossFX could not hand the playback default back, so the FxSound driver was left in place. Nothing was removed.",
    "The FxSound driver installed by CrossFX is installed.",
    "The FxSound driver installed by CrossFX was removed.",
    "Restart Windows to finish removing the FxSound driver.",
    "No FxSound driver installed by CrossFX was found. Nothing was removed.",
    "The original FxSound is installed or running, so CrossFX left the FxSound driver untouched.",
    "Another program has installed a driver on CrossFX's device, so the device was left in place. Nothing was removed.",
    "An FxSound driver installed by another program is present, so CrossFX left it untouched.",
    "The FxSound driver was not changed: the administrator prompt was cancelled.",
    "The FxSound driver could not be changed (code %s).",
    "The FxSound driver could not be changed.",
    "The FxSound driver helper is missing. Run CrossFX's setup program to manage the FxSound driver.",
];

/// The browser script's name in English (`@name`), which a removal note may quote beside the
/// translated name (`@name:xx`): a manager shows the one in its browser's language (review ua4).
const SCRIPT_NAME: &str = "CrossFX speed modes";

/// The port translations that name CrossFX less often than their English does, as (language,
/// key). Russian and Ukrainian say that Gilroy is not included without naming the program that
/// leaves it out, a sentence that reads as well without the name (S5 of the rename's string
/// table). Without the name, and not with the original's in its place: such a translation names
/// FxSound no more often than its English, which names it once.
const NAME_CROSSFX_LESS_OFTEN: [(&str, &str); 2] =
    [("ru", GILROY_EXPLAINED), ("ua", GILROY_EXPLAINED)];

#[test]
fn a_translation_names_crossfx_or_the_original_only_where_its_key_does() {
    // The name audit. No translation brings a name its English does not have: CrossFX into a
    // string about the original FxSound (the font's owner, the original running, its driver, the
    // mode named after it), nor the original's — the old name of the program — into one about
    // CrossFX. Case-sensitive: the command `crossfx` is not a name. The other way round is the
    // next test's, over the translations CrossFX wrote, and which English strings may name
    // FxSound at all is `only_the_strings_that_mean_the_original_name_fxsound`'s.
    let keys = interface_keys();
    let mut misnamed = Vec::new();
    for table in tables() {
        for key in &keys {
            let Some(value) = table.get(key) else {
                continue;
            };
            for name in NAMES {
                if value.contains(name) && !key.contains(name) {
                    misnamed.push(format!(
                        "{}: {key:?} = {value:?} names {name}",
                        table.code()
                    ));
                }
            }
        }
    }
    assert!(misnamed.is_empty(), "{}", misnamed.join("\n"));
}

#[test]
fn a_removal_note_names_the_script_as_the_manager_shows_it_in_either_language() {
    // Review ua4: the served script carries `@name:xx` per table, and a manager shows the one in
    // its browser's language. A removal note in Russian that named only «Режимы скорости
    // CrossFX» was no help in a browser in English, and the other way round.
    let mut missing = Vec::new();
    for language in &LANGUAGES[1..] {
        let port = language.port_catalogue();
        let translated = port.get(SCRIPT_NAME).unwrap_or(SCRIPT_NAME);
        for key in port.keys() {
            if !(key.starts_with("To remove the script") && key.contains(SCRIPT_NAME)) {
                continue;
            }
            let value = port.get(key).unwrap_or_default();
            if !value.contains(translated) || !value.contains(SCRIPT_NAME) {
                missing.push(format!("{}: {value:?}", language.code));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn every_port_translation_names_crossfx_as_often_as_its_english_and_the_original_where_it_does() {
    // The name audit the other way round, over the translations CrossFX wrote by hand. One that
    // drops CrossFX, or says "this FxSound" where it stood — CrossFX's own wording before the
    // rename — names the wrong program in that one language, and the test above passes it: the
    // name it carries is one its English has. So CrossFX as often as the English names it, and
    // the original wherever the English names it, at least once, since several languages name it
    // twice ("FxSound of FxSound LLC"). The original's tables are not read: the four strings of
    // theirs that name the program are derived and held by
    // `every_derived_value_names_crossfx_wherever_the_original_named_itself`, and some of the
    // original's translations never named it (the Polish hotkey's "Włącz/Wyłącz"). A listed
    // exception may leave CrossFX out, and may not name the original in its place: "this FxSound
    // does not include it" for "CrossFX cannot include it" is the same wrong program.
    let excepted = |code: &str, key: &str| {
        NAME_CROSSFX_LESS_OFTEN
            .iter()
            .any(|&(language, string)| language == code && string == key)
    };
    let mut misnamed = Vec::new();
    for language in &LANGUAGES[1..] {
        let port = language.port_catalogue();
        for key in port.keys() {
            let value = port.get(key).unwrap_or_default();
            // The browser script's English name beside its translated one, where the English names
            // the script: a manager in English shows that name (review ua4).
            let quoted = if key.contains(SCRIPT_NAME) {
                value.matches(SCRIPT_NAME).count()
            } else {
                0
            };
            let (wanted, named) = (
                key.matches(NAMES[0]).count(),
                value.matches(NAMES[0]).count() - quoted,
            );
            let (original, original_named) = (
                key.matches(NAMES[1]).count(),
                value.matches(NAMES[1]).count(),
            );
            let excused =
                named < wanted && excepted(language.code, key) && original_named <= original;
            if named != wanted && !excused {
                misnamed.push(format!(
                    "{}: {key:?} = {value:?} names {} {named} times and {} {original_named}, its \
                     English {wanted} and {original}",
                    language.code, NAMES[0], NAMES[1]
                ));
            }
            if key.contains(NAMES[1]) && !value.contains(NAMES[1]) {
                misnamed.push(format!(
                    "{}: {key:?} = {value:?} does not name the original {}",
                    language.code, NAMES[1]
                ));
            }
        }
    }
    assert!(misnamed.is_empty(), "{}", misnamed.join("\n"));

    // And each exception is still one: a translation that names CrossFX after all leaves the list.
    for (code, key) in NAME_CROSSFX_LESS_OFTEN {
        let language = LANGUAGES
            .iter()
            .find(|language| language.code == code)
            .unwrap_or_else(|| panic!("no language {code}"));
        let value = language.port_catalogue().get(key).map(str::to_owned);
        assert!(
            value.as_deref().is_some_and(|value| {
                value.matches(NAMES[0]).count() < key.matches(NAMES[0]).count()
            }),
            "{code}: {key:?} = {value:?} is no exception any more"
        );
    }
}

#[test]
fn only_the_strings_that_mean_the_original_name_fxsound() {
    // Which English strings may say FxSound at all. One the interface asks for that calls the
    // program FxSound — another of the original's own strings that name it, such as "FxSound is
    // now open-source", shown without moving it to a key of CrossFX's (`RENAMED_ORIGINALS`), or a
    // new string of CrossFX's written with the old name — reads the old name in every language
    // at once, and the audits above pass it, since its key and its translations agree. In any
    // case: `fxsound --show` is the old command.
    let keys = interface_keys();
    let misnamed: Vec<String> = keys
        .iter()
        .filter(|key| key.to_lowercase().contains("fxsound"))
        .filter(|key| !MEAN_THE_ORIGINAL.contains(&key.as_str()))
        .map(|key| format!("{key:?}"))
        .collect();
    assert!(
        misnamed.is_empty(),
        "strings that call the program FxSound — give one of the original's a key of CrossFX's in \
         RENAMED_ORIGINALS, write one of CrossFX's own with CrossFX, or list one that means the \
         original FxSound in MEAN_THE_ORIGINAL:\n  {}",
        misnamed.join("\n  ")
    );
    // And the list is of strings the interface still asks for.
    let gone: Vec<&str> = MEAN_THE_ORIGINAL
        .iter()
        .copied()
        .filter(|key| !keys.contains(*key))
        .collect();
    assert!(gone.is_empty(), "no longer asked for: {gone:?}");
}

/// Whether `value` follows the original's name with a Latin letter or an apostrophe — an ending
/// that fits the sound of "FxSound" and not of "CrossFX" (Turkish `FxSound'u`, Finnish
/// `FxSoundin`) — and so reads wrong once the name is swapped. A hyphen, a space, punctuation, a
/// CJK or Hangul particle after it fits either name.
fn inflects_the_original_name(value: &str) -> bool {
    value.match_indices(NAMES[1]).any(|(at, name)| {
        value[at + name.len()..]
            .chars()
            .next()
            .is_some_and(|next| next == '\'' || next == '\u{2019}' || is_latin_letter(next))
    })
}

/// A letter of the Latin script: ASCII, or of the Latin-1, Latin Extended and Latin Extended
/// Additional blocks.
fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || (c.is_alphabetic()
            && matches!(u32::from(c), 0x00C0..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F))
}

#[test]
fn where_the_plain_swap_inflects_the_old_name_the_port_table_says_it_again() {
    // The grammar guard. The original's four strings that name the program are read under
    // CrossFX's keys with the name swapped (`RENAMED_ORIGINALS`); where the original's value ends
    // the name with a suffix of its own, the swap leaves that suffix on the new name, and the
    // language's port table must override the new key with a form that fits it.
    let mut unrepaired = Vec::new();
    for language in &LANGUAGES[1..] {
        let (embedded, port) = (language.embedded_catalogue(), language.port_catalogue());
        for (original, renamed) in RENAMED_ORIGINALS {
            if embedded
                .get(original)
                .is_some_and(inflects_the_original_name)
                && port.get(renamed).is_none()
            {
                unrepaired.push(format!("{}: {renamed:?}", language.code));
            }
        }
    }
    assert!(unrepaired.is_empty(), "{}", unrepaired.join("\n"));
}

#[test]
fn the_grammar_guard_tells_an_ending_from_a_particle() {
    for inflected in [
        "FxSound'u Aç/Kapat",
        "FxSound\u{2019}u",
        "Avaa FxSoundin ikkuna",
        "FxSounda",
        "les FxSoundé",
    ] {
        assert!(inflects_the_original_name(inflected), "{inflected}");
    }
    for plain in [
        "Paljenje/Gašenje FxSound-a",
        "FxSoundは%sです。",
        "FxSound가 %s.",
        "打开/关闭 FxSound 窗口",
        "FxSound.",
        "FxSound",
        "No name at all",
    ] {
        assert!(!inflects_the_original_name(plain), "{plain}");
    }
}

#[test]
fn every_renamed_original_is_in_every_embedded_table() {
    // Provenance: the four keys are the original's own, in each of its twenty-nine tables, so a
    // derived value always has a source and none of the four falls back to English.
    let mut absent = Vec::new();
    for language in &LANGUAGES[1..] {
        let embedded = language.embedded_catalogue();
        for (original, _) in RENAMED_ORIGINALS {
            if embedded.get(original).is_none() {
                absent.push(format!("{}: {original:?}", language.code));
            }
        }
    }
    assert!(absent.is_empty(), "{}", absent.join("\n"));
}

#[test]
fn every_derived_value_names_crossfx_wherever_the_original_named_itself() {
    // The derived values: the old name is gone in every case, and the new one stands wherever the
    // original's value named the program.
    let mut wrong = Vec::new();
    for language in &LANGUAGES[1..] {
        let (embedded, derived) = (language.embedded_catalogue(), language.original_catalogue());
        for (original, renamed) in RENAMED_ORIGINALS {
            let (Some(source), Some(value)) = (embedded.get(original), derived.get(renamed)) else {
                wrong.push(format!("{}: {renamed:?} is not derived", language.code));
                continue;
            };
            if value.to_lowercase().contains("fxsound")
                || value.matches(NAMES[0]).count() != source.matches(NAMES[1]).count()
            {
                wrong.push(format!(
                    "{}: {renamed:?} = {value:?} from {source:?}",
                    language.code
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_literal_decoder_reads_what_rustc_reads() {
    let (text, used) = string_literal("a\\\"b\\\\c\\n\" rest").expect("closes");
    assert_eq!(text, "a\"b\\c\n");
    assert_eq!(&"a\\\"b\\\\c\\n\" rest"[used..], " rest");
    // A backslash at the end of a line swallows the break and the next line's indentation.
    let (text, _) = string_literal("one \\\n         two\"").expect("closes");
    assert_eq!(text, "one two");
    assert_eq!(string_literal("never closes"), None);
    assert_eq!(constant_name("HOTKEY_TITLE)"), "HOTKEY_TITLE");
    assert_eq!(constant_name("Self::X"), "S");
    assert_eq!(constant_name("name)"), "");
}

#[test]
fn an_argument_ends_at_its_own_comma_or_parenthesis_and_not_at_one_inside_it() {
    assert_eq!(first_argument("\"a, (b)\", &[x])"), Some("\"a, (b)\""));
    assert_eq!(
        first_argument("match p { A => \"x)\", B => \"y\" }) + 1"),
        Some("match p { A => \"x)\", B => \"y\" }")
    );
    assert_eq!(
        first_argument("if c { ')' } else { '\\'' })"),
        Some("if c { ')' } else { '\\'' }")
    );
    assert_eq!(first_argument("x.label::<'a>())"), Some("x.label::<'a>()"));
    assert_eq!(first_argument("never closes"), None);
    assert_eq!(char_literal("'\"' rest"), Some(3));
    assert_eq!(char_literal("'\\u{2026}'"), Some(10));
    assert_eq!(char_literal("'static str"), None);
}

#[test]
fn a_literal_a_branch_and_a_constant_are_read_and_anything_else_is_named() {
    let file: BTreeMap<String, Vec<String>> =
        BTreeMap::from([("HERE".to_owned(), vec!["Here".to_owned()])]);
    let anywhere: BTreeMap<String, Vec<String>> = BTreeMap::from([
        ("HERE".to_owned(), vec!["Here".to_owned()]),
        ("THERE".to_owned(), vec!["There".to_owned()]),
    ]);
    let read = |arg: &str| read_argument(arg, &file, &anywhere);
    let keys = |k: &[&str]| Argument::Keys(k.iter().map(|s| (*s).to_owned()).collect());
    assert_eq!(read(" &\"Save\""), keys(&["Save"]));
    assert_eq!(
        read("if on { \"on\" } else { \"off\" }"),
        keys(&["on", "off"])
    );
    assert_eq!(
        read("match purpose {\n    A => \"One\",\n    B => \"Two\",\n}"),
        keys(&["One", "Two"])
    );
    assert_eq!(read("HERE"), keys(&["Here"]));
    assert_eq!(read("THERE"), keys(&["There"]));
    assert_eq!(read("NOWHERE"), Argument::Unreadable("NOWHERE".to_owned()));
    assert_eq!(
        read("self.state\n    .tab.pane_title()"),
        Argument::Unreadable("self.state .tab.pane_title()".to_owned())
    );
    assert_eq!(read("name"), Argument::Unreadable("name".to_owned()));
}

#[test]
fn an_if_or_a_match_with_one_branch_that_is_not_a_literal_is_named_not_half_read() {
    // Taking `"On"` as all `tr(if c { "On" } else { name })` can be would leave `name` a string
    // no test looks at, and say nothing: the 0.3.0 hole with a literal beside it.
    let none = BTreeMap::new();
    let read = |arg: &str| read_argument(arg, &none, &none);
    let unread = |arg: &str| Argument::Unreadable(arg.to_owned());
    assert_eq!(
        read("if c { \"On\" } else { name }"),
        unread("if c { \"On\" } else { name }")
    );
    assert_eq!(
        read("if c { name } else { \"Off\" }"),
        unread("if c { name } else { \"Off\" }")
    );
    assert_eq!(
        read("if a { \"A\" } else if b { label() } else { \"C\" }"),
        unread("if a { \"A\" } else if b { label() } else { \"C\" }")
    );
    assert_eq!(
        read("match p {\n    A => \"One\",\n    B => mode.label(),\n}"),
        unread("match p { A => \"One\", B => mode.label(), }")
    );
    assert_eq!(
        read("match p { A => \"One\", B => { let s = \"Two\"; s } }"),
        unread("match p { A => \"One\", B => { let s = \"Two\"; s } }")
    );
    assert_eq!(
        read("match p { A => if c { \"x\" } else { y }, B => \"z\" }"),
        unread("match p { A => if c { \"x\" } else { y }, B => \"z\" }")
    );
    // A literal with something done to it is not that literal.
    assert_eq!(
        read("if c { \"On\".trim() } else { \"Off\" }"),
        unread("if c { \"On\".trim() } else { \"Off\" }")
    );
    assert_eq!(
        read("match p { A => { \"x\" }.to_uppercase(), B => \"y\" }"),
        unread("match p { A => { \"x\" }.to_uppercase(), B => \"y\" }")
    );
    assert_eq!(
        read("if c { \"On\" } else { \"Off\" }.to_uppercase()"),
        unread("if c { \"On\" } else { \"Off\" }.to_uppercase()")
    );
    // An `if` without an `else`, and a `match` without arms, are not strings at all.
    assert_eq!(read("if c { \"On\" }"), unread("if c { \"On\" }"));
    assert_eq!(read("match p {}"), unread("match p {}"));
    // A brace in an `if let` pattern is not mistaken for the branch.
    assert_eq!(
        read("if let Mode { level } = mode { \"x\" } else { \"y\" }"),
        unread("if let Mode { level } = mode { \"x\" } else { \"y\" }")
    );
}

#[test]
fn branches_that_are_all_literals_are_read_however_they_are_written() {
    let none = BTreeMap::new();
    let read = |arg: &str| read_argument(arg, &none, &none);
    let keys = |k: &[&str]| Argument::Keys(k.iter().map(|s| (*s).to_owned()).collect());
    assert_eq!(
        read("if a { \"A\" } else if b { \"B\" } else { \"C\" }"),
        keys(&["A", "B", "C"])
    );
    assert_eq!(
        read("if let Some(x) = y.map(|v| { v }) {\n    \"Yes\"\n} else {\n    \"No\"\n}"),
        keys(&["Yes", "No"])
    );
    assert_eq!(
        read(
            "match p {\n    // the one \"quoted\" => here is a comment\n    A => { \"x\" }\n    \
             Some(B { .. }) | C if y >= 2 => \"y\",\n    _ => if z { \"z\" } else { \"w\" },\n}"
        ),
        keys(&["x", "y", "z", "w"])
    );
    assert_eq!(
        read("match (a, b) { (1, _) => \"a, b\", _ => \"=> {\" }"),
        keys(&["a, b", "=> {"])
    );
    assert_eq!(read("{ \"Block\" }"), keys(&["Block"]));
    assert_eq!(read("\"Save\" // why\n"), keys(&["Save"]));
}

#[test]
fn a_comment_inside_an_argument_does_not_end_it() {
    assert_eq!(
        first_argument("\n    // not \"here\", or here)\n    \"Key\",\n)"),
        Some("\n    // not \"here\", or here)\n    \"Key\"")
    );
    assert_eq!(first_argument("a / b)"), Some("a / b"));
}

#[test]
fn a_definition_a_comment_and_a_longer_name_are_not_calls() {
    let none = BTreeMap::new();
    let src = "pub fn tr(key: &str) {}\n// tr(\"Commented\")\nlet s = str(\"No\");\nx.tr(\"No\");\n\
               let y = tr(\"Yes\");\nlet z = tr_args(\n    \"Also %s\",\n    &[&tr(v)],\n);\n";
    let calls = calls_to_tr(src, &none, &none);
    assert_eq!(
        calls,
        [
            Argument::Keys(vec!["Yes".to_owned()]),
            Argument::Unreadable("v".to_owned()),
            Argument::Keys(vec!["Also %s".to_owned()]),
        ]
    );
}
