//! The userscript as CrossFX serves it: the template `assets/browser/crossfx.user.js.in` with its
//! placeholders filled (design §2.1).
//!
//! - `@name:xx` / `@description:xx`: one line per translation table, in the manager's language
//!   tag ([`manager_tag`]);
//! - `@version`: [`served_rev`], i.e. [`SCRIPT_REV`] in every build but a release candidate's;
//! - `@icon`: the 32 px icon as a `data:` URL;
//! - the fallback note, in the interface language, wrapped into 3–5 comment lines;
//! - `CONFIG_JSON`: the per-install values (`K`, `S`, `E`, the ports in search order, the
//!   revision, the site lists) as JSON written as the contents of a JavaScript string, with `<`
//!   and U+2028 / U+2029 escaped too ([`config_literal`], V2-5).
//!
//! The template is pinned by a checksum beside [`SCRIPT_REV`]: a change to it without a new
//! revision fails the tests, because managers update a script only to a higher `@version`.

use std::sync::OnceLock;

use serde::Serialize;

use crossfx_core::i18n::{Catalogue, LANGUAGES};

use super::managers::{self, ManagerStatus};
use super::secrets::Secrets;

/// The script's revision: its `@version`, its `script_rev`, and what `hello` reports as
/// `script`. Raised with every change to the template (the checksum test says when).
pub const SCRIPT_REV: u32 = 1;

/// The variable a release candidate built with the cargo feature `rc-test-knobs` reads: `1`
/// serves the script one revision above [`SCRIPT_REV`] (`@version`, `script_rev`, `hello`'s
/// `script` and the status), so that the owner's live check L7 can try a manager's update
/// without a second installer (design §8.3, fix r-7). Any other value, and every build without
/// the feature, serves [`SCRIPT_REV`].
pub const REV_BUMP_VARIABLE: &str = "CROSSFX_SCRIPT_REV_BUMP";

/// How much the variable's `value` raises the served revision: 1 for `1` in a build with the
/// feature `rc-test-knobs`, 0 in every other case.
#[must_use]
pub fn revision_bump(value: Option<&str>) -> u32 {
    u32::from(cfg!(feature = "rc-test-knobs") && value.map(str::trim) == Some("1"))
}

/// The revision this CrossFX serves: [`SCRIPT_REV`], plus [`revision_bump`] of
/// [`REV_BUMP_VARIABLE`] read once per process in a build with `rc-test-knobs` (a build without
/// it does not read the variable at all).
#[must_use]
pub fn served_rev() -> u32 {
    static SERVED: OnceLock<u32> = OnceLock::new();
    *SERVED.get_or_init(|| {
        let value = if cfg!(feature = "rc-test-knobs") {
            std::env::var(REV_BUMP_VARIABLE).ok()
        } else {
            None
        };
        SCRIPT_REV + revision_bump(value.as_deref())
    })
}

/// FNV-1a (64 bit) of the template with its line ends as LF, the revision it belongs to.
pub const TEMPLATE_CHECKSUM: (u32, u64) = (1, 0xf33b_a938_b148_af56);

/// The template, as built into CrossFX.
pub const TEMPLATE: &str = include_str!("../../../../assets/browser/crossfx.user.js.in");

/// The 32 px icon the managers show.
const ICON_32: &[u8] = include_bytes!("../../../../assets/icons/apps/crossfx-32.png");

/// The three site lists of design §2.1.2, with the revision `/v1/state` serves them under. The
/// script's own constants are the same lists (revision 0 in its reports); a change here ships
/// to installed scripts with CrossFX and needs no reinstall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteLists {
    /// The revision; scripts report the one they use as `k`.
    pub rev: u64,
    /// Hosts that get the prototype hooks.
    pub hook: Vec<String>,
    /// Hosts whose rate accessors are guarded.
    pub guard: Vec<String>,
    /// Hosts the script leaves alone, beyond `@exclude`.
    pub skip: Vec<String>,
}

impl SiteLists {
    /// The lists of this CrossFX.
    #[must_use]
    pub fn current() -> Self {
        let hosts = |list: &[&str]| list.iter().map(|host| (*host).to_owned()).collect();
        Self {
            rev: 1,
            hook: hosts(&["open.spotify.com", "soundcloud.com", "music.apple.com"]),
            guard: hosts(&["open.spotify.com", "music.apple.com"]),
            skip: Vec::new(),
        }
    }
}

/// The lists as `CONFIG_JSON` carries them: no revision (the script's cached lists keep theirs).
#[derive(Serialize)]
struct ConfigSites<'a> {
    hook: &'a [String],
    guard: &'a [String],
    skip: &'a [String],
}

/// The fields of `CONFIG_JSON`, exactly the ones the script checks (design §2.1; WP3's report).
#[derive(Serialize)]
struct Config<'a> {
    key: &'a str,
    proof: &'a str,
    events: &'a str,
    ports: &'a [u16],
    script_rev: u32,
    sites: ConfigSites<'a>,
}

/// JSON text written as the contents of a JavaScript string literal in double quotes:
/// `serde_json`'s string escaping, plus `<` as `<` (no `</script>` can close anything) and
/// U+2028 / U+2029 as escapes (line terminators in older engines).
#[must_use]
pub fn js_string_contents(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| String::from("\"\""));
    let inner = &quoted[1..quoted.len() - 1];
    let mut out = String::with_capacity(inner.len() + 16);
    for c in inner.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// The `CONFIG_JSON` literal's contents for these secrets, ports and lists.
#[must_use]
pub fn config_literal(secrets: &Secrets, ports: &[u16], sites: &SiteLists) -> String {
    let config = Config {
        key: secrets.key(),
        proof: secrets.proof(),
        events: secrets.events(),
        ports,
        script_rev: served_rev(),
        sites: ConfigSites {
            hook: &sites.hook,
            guard: &sites.guard,
            skip: &sites.skip,
        },
    };
    let json = serde_json::to_string(&config).unwrap_or_default();
    js_string_contents(&json)
}

/// The language tag a manager matches `@name:xx` against, for one of the tables' codes: BCP 47,
/// where the tables use the original FxSound's own codes (`ua` Ukrainian, `ba` Bosnian, `no`
/// Norwegian Bokmål, `pt-br`).
#[must_use]
pub fn manager_tag(code: &str) -> &str {
    match code {
        "ua" => "uk",
        "ba" => "bs",
        "no" => "nb",
        "pt-br" => "pt-BR",
        other => other,
    }
}

/// The script's name and description in one language. `tr` is that language's translation.
#[must_use]
pub fn script_strings(tr: &dyn Fn(&str) -> String) -> (String, String) {
    (
        tr("CrossFX speed modes"),
        tr("Normal / Slowed / Speed / Slowed + Reverb modes of CrossFX for web players"),
    )
}

/// The note for a reader who sees the script's text instead of an install page, in one line.
#[must_use]
pub fn fallback_note(scriptcat: ManagerStatus, tr: &dyn Fn(&str) -> String) -> String {
    let managers = managers::recommended(scriptcat, tr);
    tr(
        "If you see this text instead of an install page: install %s, or in the script manager \
         choose “Import from URL” or “Install from URL” and paste the address of this page. The \
         CrossFX page in the other tab explains more.",
    )
    .replacen("%s", &managers, 1)
}

/// `text` with every JavaScript line terminator (and NEL) made a space, so that it cannot end
/// a `//` comment early.
#[must_use]
pub fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{85}' => ' ',
            c => c,
        })
        .collect()
}

/// `text` (one line) broken into 3 to 5 lines of about equal length: at a space near each
/// break point where there is one (a word stays whole), else between two characters (Chinese,
/// Japanese and Thai write without spaces).
#[must_use]
pub fn wrap_note(text: &str) -> Vec<String> {
    let chars: Vec<char> = one_line(text).trim().chars().collect();
    let count = chars.len();
    let lines = match count {
        0..=149 => 3,
        150..=299 => 4,
        _ => 5,
    };
    if count < lines {
        return vec![chars.iter().collect()];
    }
    let mut out = Vec::with_capacity(lines);
    let mut start = 0;
    for line in 1..lines {
        let target = count * line / lines;
        let window = count / (lines * 3);
        let lowest = (start + 1).max(target.saturating_sub(window));
        // A break at a space leaves at least one character for each line still to come.
        let highest = (target + window).min(count - (lines - line) - 1);
        let space = (lowest..=highest)
            .filter(|&at| chars[at] == ' ')
            .min_by_key(|&at| at.abs_diff(target));
        let (end, next) = match space {
            Some(at) => (at, at + 1),
            None => {
                let at = target.clamp(start + 1, count - (lines - line));
                (at, at)
            }
        };
        out.push(
            chars[start..end]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned(),
        );
        start = next;
    }
    out.push(chars[start..].iter().collect::<String>().trim().to_owned());
    out
}

/// Build the parts every served copy shares (the 29 tables' metadata lines, the icon), so that
/// the server's workers, on their small stacks, never do it.
pub fn warm_up() {
    let _ = localised_metadata();
    let _ = icon_base64();
}

/// The 32 px icon in base64.
fn icon_base64() -> &'static str {
    static ICON: OnceLock<String> = OnceLock::new();
    ICON.get_or_init(|| base64(ICON_32))
}

/// Standard base64 with padding.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The localised `@name:xx` and `@description:xx` lines of every table, built once: they do not
/// depend on the interface language.
fn localised_metadata() -> &'static (String, String) {
    static LINES: OnceLock<(String, String)> = OnceLock::new();
    LINES.get_or_init(|| {
        let mut names = Vec::new();
        let mut descriptions = Vec::new();
        for language in &LANGUAGES[1..] {
            let catalogue = Catalogue::for_language(language);
            let lookup = |key: &str| {
                catalogue.get(key).map_or_else(
                    || key.to_owned(),
                    |text| text.replace(crossfx_core::i18n::BREAK, ""),
                )
            };
            let (name, description) = script_strings(&lookup);
            let tag = manager_tag(language.code);
            names.push(format!("// @name:{tag}  {}", one_line(&name).trim()));
            descriptions.push(format!(
                "// @description:{tag} {}",
                one_line(&description).trim()
            ));
        }
        (names.join("\n"), descriptions.join("\n"))
    })
}

/// Everything one served copy of the script is filled with.
#[derive(Debug, Clone)]
pub struct Fill<'a> {
    /// `K`, `S` and `E`.
    pub secrets: &'a Secrets,
    /// The candidate ports in search order, `last_port` first.
    pub ports: &'a [u16],
    /// The site lists served now.
    pub sites: &'a SiteLists,
    /// The fallback note in the interface language, one line ([`fallback_note`]).
    pub note: &'a str,
}

/// The template filled for one install.
#[must_use]
pub fn fill(values: &Fill<'_>) -> String {
    fill_template(TEMPLATE, values)
}

/// [`fill`] over any template text (the tests feed it the real one with hostile values).
#[must_use]
pub fn fill_template(template: &str, values: &Fill<'_>) -> String {
    let template = template.replace("\r\n", "\n");
    let (names, descriptions) = localised_metadata();
    let note = wrap_note(values.note).join("\n// ");
    let config = config_literal(values.secrets, values.ports, values.sites);
    let mut out = String::with_capacity(template.len() + names.len() + descriptions.len() + 2048);
    for (index, line) in template.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match line {
            "// @name:{LANG}  {NAME}" => out.push_str(names),
            "// @description:{LANG} {DESCRIPTION}" => out.push_str(descriptions),
            "// {FALLBACK_NOTE}" => {
                out.push_str("// ");
                out.push_str(&note);
            }
            line if line.contains("{SCRIPT_REV}") => {
                out.push_str(&line.replacen("{SCRIPT_REV}", &served_rev().to_string(), 1));
            }
            line if line.contains("{ICON_32}") => {
                out.push_str(&line.replacen("{ICON_32}", icon_base64(), 1));
            }
            line if line.contains("\"{CONFIG}\"") => {
                out.push_str(&line.replacen("{CONFIG}", &config, 1));
            }
            line => out.push_str(line),
        }
    }
    out
}

/// FNV-1a, 64 bit, of `text` with its line ends as LF.
#[must_use]
pub fn checksum(text: &str) -> u64 {
    text.replace("\r\n", "\n")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

#[cfg(test)]
mod tests;
