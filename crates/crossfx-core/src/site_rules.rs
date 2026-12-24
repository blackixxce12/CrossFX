//! The rules for sites (1.3.0, R-6): a site with a speed mode of its own, whatever the mode
//! CrossFX is in. The settings file's `[[speed_site_rules]]`.
//!
//! CrossFX itself picks the rule of each frame that asks (`crossfx-app`'s `browser::api`), so the
//! list never reaches a page. A rule covers its site and the subdomains; the more exact one wins
//! ([`resolve`]).
//!
//! A site is compared as the browser spells it in `location.hostname`: lower case, ASCII, with
//! `xn--` labels for the letters outside it. [`normalise_site`] brings what a user types or pastes
//! to that form.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::SpeedMode;
use crate::speed::{WIDE_RATE_LIMITS, number_from_toml, round_to_step};

/// The most rules that act, and that the window lets a user make. A longer list, written by hand
/// or by a later version, is kept whole in the file.
pub const MAX_SITE_RULES: usize = 64;

/// The longest site name, and the longest part of one between dots (RFC 1035).
const MAX_SITE: usize = 253;
const MAX_LABEL: usize = 63;

/// How many of a site's parts the shorter names [`site_tails`] goes through have at most.
const LONGEST_TAIL: usize = 4;

/// A site address, understood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// As the browser spells it: lower-case ASCII, `xn--e1afmkfd.xn--p1ai`.
    pub host: String,
    /// As the user reads it, and as the settings keep it: `пример.рф`.
    pub shown: String,
}

/// The site `text` names, or `None` when it is not a site address.
///
/// `text` may be a whole link: the scheme, a user name, the port, the path and a leading `www.`
/// are cut. An IP address and a name of one part (`localhost`) are no sites, as in the script's
/// own `isHost`.
#[must_use]
pub fn normalise_site(text: &str) -> Option<Site> {
    let text = text.trim();
    let (rest, link) = match text.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => (rest, true),
        _ => (text, false),
    };
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let mut host = &rest[..end];
    if link && let Some((_, after)) = host.rsplit_once('@') {
        host = after;
    }
    if let Some((before, port)) = host.rsplit_once(':')
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        host = before;
    }
    // Browsers take these three for the dot as well (UTS #46), and a keyboard with an East Asian
    // input method types them.
    let mut shown = String::with_capacity(host.len());
    for c in host.chars() {
        match c {
            '\u{3002}' | '\u{ff0e}' | '\u{ff61}' => shown.push('.'),
            // By the character: the whole string's lower case ends a Greek word with another sigma
            // than the browser does.
            _ => shown.extend(c.to_lowercase()),
        }
    }
    if shown.ends_with('.') {
        shown.pop();
    }
    if let Some(bare) = shown.strip_prefix("www.")
        && bare.contains('.')
    {
        shown = bare.to_owned();
    }

    let mut host = String::with_capacity(shown.len());
    let mut labels = 0;
    let mut last_is_a_number = false;
    for label in shown.split('.') {
        if labels > 0 {
            host.push('.');
        }
        labels += 1;
        let start = host.len();
        if label.is_ascii() {
            host.push_str(label);
        } else {
            if label.chars().any(is_no_letter) {
                return None;
            }
            host.push_str("xn--");
            punycode(label, &mut host)?;
        }
        let ascii = &host[start..];
        if ascii.is_empty()
            || ascii.len() > MAX_LABEL
            || !ascii
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return None;
        }
        last_is_a_number = ascii.bytes().all(|byte| byte.is_ascii_digit());
    }
    (labels >= 2 && !last_is_a_number && host.len() <= MAX_SITE).then_some(Site { host, shown })
}

/// Whether `text` is the scheme of a link (RFC 3986).
fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// A character no site name has, among those the ASCII rule does not see: blanks, controls, the
/// signs of Latin-1 and the general punctuation (dashes and quotes that a word processor puts in),
/// but not the two joiners some scripts need.
fn is_no_letter(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '\u{80}'..='\u{b6}' | '\u{b8}'..='\u{bf}' | '\u{d7}' | '\u{f7}')
        || matches!(c, '\u{2000}'..='\u{200b}' | '\u{200e}'..='\u{206f}')
        || matches!(c, '\u{feff}' | '\u{fff0}'..='\u{ffff}')
        || (c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-')
}

/// `label` encoded by RFC 3492, without the `xn--`, added to `out`; `None` when the numbers
/// overflow, which no label of a sensible length does.
fn punycode(label: &str, out: &mut String) -> Option<()> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;

    let digit = |value: u32| {
        // 0–25 are a–z, 26–35 are 0–9.
        let byte = if value < 26 {
            u32::from(b'a') + value
        } else {
            u32::from(b'0') + value - 26
        };
        char::from_u32(byte)
    };

    let chars: Vec<u32> = label.chars().map(u32::from).collect();
    let basic = u32::try_from(chars.iter().filter(|&&c| c < 0x80).count()).ok()?;
    out.extend(label.chars().filter(char::is_ascii));
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (0x80_u32, 0_u32, 72_u32);
    let mut handled = basic;
    let length = u32::try_from(chars.len()).ok()?;
    while handled < length {
        let next = chars.iter().copied().filter(|&c| c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(handled + 1)?)?;
        n = next;
        for &c in &chars {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c != n {
                continue;
            }
            let mut q = delta;
            let mut k = BASE;
            loop {
                let t = k.saturating_sub(bias).clamp(T_MIN, T_MAX);
                if q < t {
                    break;
                }
                out.push(digit(t + (q - t) % (BASE - t))?);
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            out.push(digit(q)?);
            // The bias for the next one.
            delta /= if handled == basic { DAMP } else { 2 };
            delta += delta / (handled + 1);
            let mut k = 0;
            while delta > ((BASE - T_MIN) * T_MAX) / 2 {
                delta /= BASE - T_MIN;
                k += BASE;
            }
            bias = k + (BASE - T_MIN + 1) * delta / (delta + SKEW);
            delta = 0;
            handled += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(())
}

/// The names a rule for `host` may stand under, the most exact first: `host` itself, then its last
/// four, three and two parts. Never more than four names, which is what a script sends the
/// fingerprints of; so a rule for a name of five parts or more covers that very name only.
pub fn site_tails(host: &str) -> impl Iterator<Item = &str> {
    let parts = host.split('.').count();
    std::iter::once(host).chain(
        (2..=LONGEST_TAIL)
            .rev()
            .filter(move |&tail| tail < parts)
            .filter_map(move |tail| host.splitn(parts - tail + 1, '.').last()),
    )
}

/// The rule for `host`, a name as `location.hostname` has it: the one that names the most of it.
#[must_use]
pub fn resolve<'a>(rules: &'a [ResolvedRule], host: &str) -> Option<&'a ResolvedRule> {
    site_tails(host).find_map(|tail| rules.iter().find(|rule| rule.host == tail))
}

/// A rule that acts, with everything the server needs of the settings worked out
/// ([`crate::Settings::resolved_site_rules`]).
#[derive(Clone, PartialEq)]
pub struct ResolvedRule {
    /// The site, as the browser spells it ([`Site::host`]).
    pub host: String,
    /// The mode on it.
    pub mode: SpeedMode,
    /// The speed on it: the rule's own, or the mode's; `None` in Normal.
    pub rate: Option<f64>,
    /// Whether the players on it get the reverb.
    pub reverb_on: bool,
}

impl std::fmt::Debug for ResolvedRule {
    /// Without the site: the server's state is printed with its rules, and which sites a user has
    /// rules for is nobody's business in a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedRule")
            .field("mode", &self.mode)
            .field("rate", &self.rate)
            .field("reverb_on", &self.reverb_on)
            .finish_non_exhaustive()
    }
}

const SITE_KEY: &str = "site";
const MODE_KEY: &str = "mode";
const RATE_KEY: &str = "rate";

/// One rule, as the settings file has it. What this version cannot use — an address that is none,
/// a mode it does not know, a value of the wrong type — is kept word for word, and the rule does
/// not act ([`SiteRule::is_supported`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiteRule {
    /// The site, as the user reads it ([`Site::shown`]).
    pub site: String,
    /// The mode's key ([`SpeedMode::key`]).
    pub mode: String,
    /// The site's own speed; `None` is the mode's.
    pub rate: Option<f64>,
    /// Every other key, and a known one with a value of the wrong type.
    pub extra: toml::Table,
    /// An entry of the list that is no table at all.
    odd: Option<toml::Value>,
}

impl SiteRule {
    /// A rule for `site`. `rate` counts in a mode that changes the speed only.
    #[must_use]
    pub fn new(site: &Site, mode: SpeedMode, rate: Option<f64>) -> Self {
        let mut rule = Self {
            site: site.shown.clone(),
            ..Self::default()
        };
        rule.set_mode(mode);
        rule.set_rate(rate);
        rule
    }

    /// The site as the browser spells it, when it is one.
    #[must_use]
    pub fn host(&self) -> Option<String> {
        normalise_site(&self.site).map(|site| site.host)
    }

    /// The mode, when this version knows it.
    #[must_use]
    pub fn speed_mode(&self) -> Option<SpeedMode> {
        SpeedMode::parse(&self.mode)
    }

    /// Whether this version can follow the rule: «Not supported by this version» otherwise.
    #[must_use]
    pub fn is_supported(&self) -> bool {
        self.acts().is_some()
    }

    /// The site as the browser spells it and the mode, of a rule this version can follow.
    fn acts(&self) -> Option<(String, SpeedMode)> {
        let read = self.odd.is_none()
            && [SITE_KEY, MODE_KEY, RATE_KEY]
                .iter()
                .all(|key| !self.extra.contains_key(*key));
        let mode = self.speed_mode().filter(|_| read)?;
        Some((self.host()?, mode))
    }

    /// What tells the entry `value` of the file's list from the others when a session's changes
    /// are merged into a file it could not read ([`crate::held::merge`]): the site, of a rule
    /// that acts. One that does not has no key: it is kept, and never takes the place of the rule
    /// for its site that does act.
    pub(crate) fn merge_key(value: &toml::Value) -> Option<String> {
        Self::from_toml(value.clone()).acts().map(|(host, _)| host)
    }

    /// Set the mode; Normal has no speed of its own, so the rule's goes with it. The mode's own
    /// speed is taken after a change, since a speed of Slowed is none of Speed's.
    pub fn set_mode(&mut self, mode: SpeedMode) {
        if self.speed_mode() != Some(mode) {
            self.set_rate(None);
        }
        self.extra.remove(MODE_KEY);
        mode.key().clone_into(&mut self.mode);
    }

    /// Set the site's own speed, or take the mode's.
    pub fn set_rate(&mut self, rate: Option<f64>) {
        self.extra.remove(RATE_KEY);
        self.rate = rate
            .filter(|_| self.speed_mode().is_some_and(SpeedMode::is_rate_mode))
            .and_then(clean_rate);
    }

    fn from_toml(value: toml::Value) -> Self {
        let toml::Value::Table(mut table) = value else {
            return Self {
                odd: Some(value),
                ..Self::default()
            };
        };
        let mut rule = Self::default();
        if let Some(site) = table.get(SITE_KEY).and_then(toml::Value::as_str) {
            site.clone_into(&mut rule.site);
            table.remove(SITE_KEY);
        }
        if let Some(mode) = table.get(MODE_KEY).and_then(toml::Value::as_str) {
            mode.clone_into(&mut rule.mode);
            table.remove(MODE_KEY);
        }
        if let Some(rate) = table
            .get(RATE_KEY)
            .and_then(number_from_toml)
            .and_then(clean_rate)
        {
            rule.rate = Some(rate);
            table.remove(RATE_KEY);
        }
        rule.extra = table;
        rule
    }

    fn to_toml(&self) -> toml::Value {
        if let Some(odd) = &self.odd {
            return odd.clone();
        }
        let mut table = self.extra.clone();
        // A key that could not be read is in `extra`, and stays as it was; one that was absent
        // stays so.
        if !self.site.is_empty() {
            table.insert(SITE_KEY.to_owned(), self.site.clone().into());
        }
        if !self.mode.is_empty() {
            table.insert(MODE_KEY.to_owned(), self.mode.clone().into());
        }
        if let Some(rate) = self.rate {
            table.insert(RATE_KEY.to_owned(), rate.into());
        }
        toml::Value::Table(table)
    }
}

/// A rule's speed on the step and within the widest range there is; the mode's own range narrows
/// it when the rule acts, so that the wide range switched off and on again finds it as it was.
fn clean_rate(rate: f64) -> Option<f64> {
    rate.is_finite()
        .then(|| round_to_step(rate).clamp(WIDE_RATE_LIMITS.0, WIDE_RATE_LIMITS.1))
}

/// Why a rule cannot be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteRuleError {
    /// «There is a rule for this site already».
    Duplicate,
    /// There are [`MAX_SITE_RULES`].
    Full,
    /// This version cannot follow it ([`SiteRule::is_supported`]).
    Unsupported,
}

/// The settings file's `[[speed_site_rules]]`, in the user's order. Read without ever failing, and
/// written only when there are any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiteRules {
    rules: Vec<SiteRule>,
    /// A `speed_site_rules` that is no list, kept until there is a rule to write in its place.
    odd: Option<toml::Value>,
}

impl SiteRules {
    /// The rules, those that do not act among them.
    #[must_use]
    pub fn as_slice(&self) -> &[SiteRule] {
        &self.rules
    }

    /// Nothing to write.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.odd.is_none()
    }

    /// The rules that act, each with its site as the browser spells it: supported, among the first
    /// [`MAX_SITE_RULES`], and the first for their site (a second one can only be a hand edit).
    pub fn active(&self) -> impl Iterator<Item = (String, SpeedMode, &SiteRule)> {
        let mut seen = std::collections::HashSet::new();
        self.rules
            .iter()
            .take(MAX_SITE_RULES)
            .filter_map(move |rule| {
                let (host, mode) = rule.acts()?;
                seen.insert(host.clone()).then_some((host, mode, rule))
            })
    }

    /// Add a rule at the end.
    ///
    /// # Errors
    /// There is one for the site already, the list is full, or the rule would not act.
    pub fn add(&mut self, rule: SiteRule) -> Result<(), SiteRuleError> {
        let (host, _) = rule.acts().ok_or(SiteRuleError::Unsupported)?;
        if self
            .rules
            .iter()
            .any(|old| old.host().as_ref() == Some(&host))
        {
            return Err(SiteRuleError::Duplicate);
        }
        if self.rules.len() >= MAX_SITE_RULES {
            return Err(SiteRuleError::Full);
        }
        self.rules.push(rule);
        Ok(())
    }

    /// The rule at `index`, to change its mode or speed.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut SiteRule> {
        self.rules.get_mut(index)
    }

    /// Take the rule at `index` out. Whether there was one.
    pub fn remove(&mut self, index: usize) -> bool {
        (index < self.rules.len())
            .then(|| self.rules.remove(index))
            .is_some()
    }

    /// The rules a `speed_site_rules` value stands for.
    #[must_use]
    pub fn from_toml(value: toml::Value) -> Self {
        let toml::Value::Array(entries) = value else {
            log::warn!(
                "settings.toml: speed_site_rules is not a list; ignored, and kept in the file"
            );
            return Self {
                rules: Vec::new(),
                odd: Some(value),
            };
        };
        let rules: Vec<_> = entries.into_iter().map(SiteRule::from_toml).collect();
        let unsupported = rules.iter().filter(|rule| !rule.is_supported()).count();
        if unsupported > 0 {
            // The number only: a log goes into bug reports, and a site is the user's own business.
            log::warn!(
                "settings.toml: {unsupported} of {} speed_site_rules are not rules this version \
                 can follow; ignored, and kept in the file",
                rules.len()
            );
        }
        Self { rules, odd: None }
    }

    fn to_toml(&self) -> toml::Value {
        match &self.odd {
            Some(odd) if self.rules.is_empty() => odd.clone(),
            _ => toml::Value::Array(self.rules.iter().map(SiteRule::to_toml).collect()),
        }
    }
}

impl Serialize for SiteRules {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_toml().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SiteRules {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        toml::Value::deserialize(deserializer).map(Self::from_toml)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    fn host(text: &str) -> Option<String> {
        normalise_site(text).map(|site| site.host)
    }

    fn site(text: &str) -> Site {
        normalise_site(text).unwrap_or_else(|| panic!("{text} is a site"))
    }

    fn read(text: &str) -> Settings {
        toml::from_str(text).expect("the settings never fail on speed_site_rules")
    }

    fn rule(text: &str, mode: SpeedMode) -> ResolvedRule {
        ResolvedRule {
            host: site(text).host,
            mode,
            rate: None,
            reverb_on: false,
        }
    }

    #[test]
    fn a_link_an_address_and_a_name_come_to_the_same_site() {
        for text in [
            "youtube.com",
            "  YouTube.com ",
            "www.youtube.com",
            "WWW.YOUTUBE.COM",
            "youtube.com.",
            "youtube.com/",
            "youtube.com:443",
            "youtube.com:",
            "https://youtube.com",
            "https://www.youtube.com/watch?v=abc#t=1",
            "http://youtube.com:8080/a:b@c",
            "https://user:pass@youtube.com/",
            "youtube.com?x=1",
            "youtube\u{3002}com",
        ] {
            assert_eq!(host(text).as_deref(), Some("youtube.com"), "{text:?}");
        }
        assert_eq!(
            host("https://music.youtube.com/").as_deref(),
            Some("music.youtube.com")
        );
        assert_eq!(host("www.com").as_deref(), Some("www.com"), "a site itself");
        assert_eq!(
            host("www2.a-b.example").as_deref(),
            Some("www2.a-b.example")
        );
        assert_eq!(host("1.example").as_deref(), Some("1.example"));
    }

    #[test]
    fn what_is_no_site_address_is_refused() {
        for text in [
            "",
            " ",
            ".",
            "com",
            "localhost",
            "http://localhost:3000/",
            "192.168.1.1",
            "https://127.0.0.1/",
            "[::1]",
            "http://[2001:db8::1]/",
            ".youtube.com",
            "youtube..com",
            "youtube.com..",
            "you tube.com",
            "you_tube.com",
            "*.youtube.com",
            "me@youtube.com",
            "mailto:me@youtube.com",
            "https://",
            "file:///C:/a.mp4",
            "при мер.рф",
            "при\u{2014}мер.рф",
            "при_мер.рф",
            "«пример».рф",
        ] {
            assert_eq!(normalise_site(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_lengths_are_the_dns_ones() {
        let label = "a".repeat(63);
        assert!(host(&format!("{label}.com")).is_some());
        assert!(host(&format!("a{label}.com")).is_none());
        // 63 + 1 + 63 + 1 + 63 + 1 + 61 = 253.
        let longest = format!("{label}.{label}.{label}.{}", "b".repeat(61));
        assert_eq!(longest.len(), 253);
        assert!(host(&longest).is_some());
        let longer = format!("{label}.{label}.{label}.{}", "b".repeat(62));
        assert!(host(&longer).is_none());
        // The limit is on what the browser spells, not on what was typed.
        assert!(host(&format!("{}.рф", "я".repeat(63))).is_none());
    }

    #[test]
    fn letters_outside_ascii_are_spelt_as_the_browser_spells_them() {
        for (text, spelt) in [
            ("пример.рф", "xn--e1afmkfd.xn--p1ai"),
            ("ПРИМЕР.РФ", "xn--e1afmkfd.xn--p1ai"),
            ("https://www.пример.рф/путь", "xn--e1afmkfd.xn--p1ai"),
            ("bücher.example", "xn--bcher-kva.example"),
            ("münchen.de", "xn--mnchen-3ya.de"),
            ("例え.テスト", "xn--r8jz45g.xn--zckzah"),
            ("ουτοπία.δπθ.gr", "xn--kxae4bafwg.xn--pxaix.gr"),
        ] {
            assert_eq!(host(text).as_deref(), Some(spelt), "{text}");
        }
        assert_eq!(site("WWW.Пример.рф").shown, "пример.рф");
        // The name the browser spells is the same site.
        assert_eq!(site("xn--e1afmkfd.xn--p1ai").host, site("пример.рф").host);
    }

    #[test]
    fn punycode_follows_the_samples_of_rfc_3492() {
        for (text, encoded) in [
            // 7.1 (B), (D), (G) and (S), in the lower case a site name has.
            ("他们为什么不说中文", "ihqwcrb4cv8a8dqg056pqjye"),
            ("pročprostěnemluvíčesky", "proprostnemluvesky-uyb24dma41a"),
            (
                "なぜみんな日本語を話してくれないのか",
                "n8jok5ay5dzabd5bym9f0cm5685rrjetr6pdxa",
            ),
            ("3年b組金八先生", "3b-ww4c5e180e575a65lsy2b"),
        ] {
            let mut out = String::new();
            punycode(text, &mut out).expect("encodes");
            assert_eq!(out, encoded, "{text}");
        }
    }

    #[test]
    fn a_name_has_at_most_four_tails_the_most_exact_first() {
        let tails = |host: &'static str| site_tails(host).collect::<Vec<_>>();
        assert_eq!(tails("youtube.com"), ["youtube.com"]);
        assert_eq!(
            tails("music.youtube.com"),
            ["music.youtube.com", "youtube.com"]
        );
        assert_eq!(
            tails("a.b.c.example.com"),
            [
                "a.b.c.example.com",
                "b.c.example.com",
                "c.example.com",
                "example.com"
            ]
        );
        assert_eq!(
            tails("a.b.c.d.e.example.com"),
            [
                "a.b.c.d.e.example.com",
                "d.e.example.com",
                "e.example.com",
                "example.com"
            ],
            "the site itself is never left out of a long name"
        );
        assert_eq!(tails("localhost"), ["localhost"]);
    }

    #[test]
    fn the_more_exact_rule_wins_and_covers_the_subdomains() {
        let rules = [
            rule("youtube.com", SpeedMode::Original),
            rule("music.youtube.com", SpeedMode::Slowed),
        ];
        let mode = |host: &str| resolve(&rules, host).map(|rule| rule.mode);
        assert_eq!(mode("youtube.com"), Some(SpeedMode::Original));
        assert_eq!(mode("www.youtube.com"), Some(SpeedMode::Original));
        assert_eq!(mode("music.youtube.com"), Some(SpeedMode::Slowed));
        assert_eq!(mode("a.b.c.d.music.youtube.com"), Some(SpeedMode::Slowed));
        assert_eq!(mode("notyoutube.com"), None);
        assert_eq!(mode("youtube.com.example"), None);
        assert_eq!(mode("com"), None);
    }

    #[test]
    fn the_rules_round_trip_through_the_file() {
        let mut settings = Settings::default();
        assert!(settings.speed_site_rules.is_empty());
        let text = toml::to_string_pretty(&settings).expect("serialise");
        assert!(!text.contains("speed_site_rules"), "{text}");

        let rules = &mut settings.speed_site_rules;
        rules
            .add(SiteRule::new(
                &site("youtube.com"),
                SpeedMode::Original,
                Some(1.5),
            ))
            .expect("added");
        rules
            .add(SiteRule::new(
                &site("Пример.рф"),
                SpeedMode::Speed,
                Some(1.504),
            ))
            .expect("added");
        let text = toml::to_string_pretty(&settings).expect("serialise");
        assert_eq!(text.matches("[[speed_site_rules]]").count(), 2, "{text}");
        assert!(text.contains("site = \"пример.рф\""), "{text}");
        assert!(text.contains("mode = \"original\""), "{text}");
        assert_eq!(
            text.matches("rate = 1.5\n").count(),
            1,
            "none in Normal: {text}"
        );
        assert_eq!(read(&text).speed_site_rules, settings.speed_site_rules);
    }

    #[test]
    fn a_rule_is_added_once_and_only_when_it_can_act() {
        let mut rules = SiteRules::default();
        let add = |rules: &mut SiteRules, text: &str| {
            rules.add(SiteRule::new(&site(text), SpeedMode::Slowed, None))
        };
        assert_eq!(add(&mut rules, "пример.рф"), Ok(()));
        assert_eq!(
            add(&mut rules, "https://www.xn--e1afmkfd.xn--p1ai/"),
            Err(SiteRuleError::Duplicate)
        );
        assert_eq!(
            rules.add(SiteRule {
                site: "nowhere".into(),
                mode: "slowed".into(),
                ..SiteRule::default()
            }),
            Err(SiteRuleError::Unsupported)
        );
        for index in 1..MAX_SITE_RULES {
            assert_eq!(add(&mut rules, &format!("s{index}.example")), Ok(()));
        }
        assert_eq!(add(&mut rules, "more.example"), Err(SiteRuleError::Full));
        assert!(rules.remove(0));
        assert!(!rules.remove(MAX_SITE_RULES));
        assert_eq!(add(&mut rules, "more.example"), Ok(()));
        assert_eq!(rules.as_slice().len(), MAX_SITE_RULES);
    }

    #[test]
    fn what_is_not_understood_is_kept_word_for_word_and_does_nothing() {
        let text = "\
speed_modes_off = true

[[speed_site_rules]]
mode = \"hyperspeed\"
site = \"a.example\"

[[speed_site_rules]]
mode = \"slowed\"
site = \"not a site\"

[[speed_site_rules]]
mode = \"speed\"
rate = \"fast\"
site = \"b.example\"

[[speed_site_rules]]
mode = 4
site = \"c.example\"

[[speed_site_rules]]
future = true
mode = \"slowed\"
rate = 0.8
site = \"d.example\"

[[speed_site_rules]]
";
        let settings = read(text);
        assert!(settings.speed_modes_off, "the rest of the file is read");
        let rules = &settings.speed_site_rules;
        assert_eq!(
            rules
                .as_slice()
                .iter()
                .map(SiteRule::is_supported)
                .collect::<Vec<_>>(),
            [false, false, false, false, true, false]
        );
        let active: Vec<_> = rules.active().map(|(host, mode, _)| (host, mode)).collect();
        assert_eq!(active, [("d.example".to_owned(), SpeedMode::Slowed)]);
        let again = toml::to_string_pretty(&settings).expect("serialise");
        let whole: toml::Table = text.parse().expect("toml");
        let written: toml::Table = again.parse().expect("toml");
        assert_eq!(written["speed_site_rules"], whole["speed_site_rules"]);

        // A list that is none, and an entry that is none.
        for (text, count) in [
            ("5", 0),
            ("[7, { site = \"e.example\", mode = \"speed\" }]", 2),
        ] {
            let settings = read(&format!("speed_site_rules = {text}\n"));
            assert_eq!(settings.speed_site_rules.as_slice().len(), count, "{text}");
            assert!(!settings.speed_site_rules.is_empty());
            let again = toml::to_string_pretty(&settings).expect("serialise");
            let back: toml::Table = again.parse().expect("toml");
            let whole: toml::Table = format!("v = {text}").parse().expect("toml");
            assert_eq!(back["speed_site_rules"], whole["v"], "{again}");
        }
    }

    #[test]
    fn a_hand_written_list_acts_by_its_first_rule_for_a_site_and_its_first_sixty_four() {
        use std::fmt::Write as _;

        let mut text = String::new();
        for (site, mode) in [
            ("https://www.YouTube.com/", "Slowed+Reverb"),
            ("youtube.com", "speed"),
        ] {
            writeln!(
                text,
                "[[speed_site_rules]]\nsite = \"{site}\"\nmode = \"{mode}\""
            )
            .expect("write");
        }
        for index in 0..70 {
            writeln!(
                text,
                "[[speed_site_rules]]\nsite = \"s{index}.example\"\nmode = \"speed\""
            )
            .expect("write");
        }
        let rules = read(&text).speed_site_rules;
        assert_eq!(rules.as_slice().len(), 72, "none is lost");
        let active: Vec<_> = rules.active().map(|(host, mode, _)| (host, mode)).collect();
        assert_eq!(active.len(), MAX_SITE_RULES - 1);
        assert_eq!(
            active[0],
            ("youtube.com".to_owned(), SpeedMode::SlowedReverb)
        );
        assert_eq!(active[1].0, "s0.example");
    }

    #[test]
    fn a_rule_changes_its_mode_and_speed() {
        let mut rule = SiteRule::new(&site("a.example"), SpeedMode::Slowed, Some(0.7));
        assert_eq!(rule.rate, Some(0.7));
        rule.set_mode(SpeedMode::Slowed);
        assert_eq!(rule.rate, Some(0.7), "the same mode keeps it");
        rule.set_mode(SpeedMode::Speed);
        assert_eq!(rule.rate, None);
        rule.set_rate(Some(9.0));
        assert_eq!(rule.rate, Some(4.0));
        rule.set_rate(Some(f64::NAN));
        assert_eq!(rule.rate, None);
        rule.set_mode(SpeedMode::Original);
        rule.set_rate(Some(1.5));
        assert_eq!(rule.rate, None);

        // Setting what could not be read makes the rule one that acts.
        let text = "[[speed_site_rules]]\nsite = \"a.example\"\nmode = 4\nrate = \"x\"\n";
        let mut rules = read(text).speed_site_rules;
        let rule = rules.get_mut(0).expect("a rule");
        rule.set_mode(SpeedMode::Speed);
        assert!(rule.is_supported(), "{rule:?}");
    }
}
