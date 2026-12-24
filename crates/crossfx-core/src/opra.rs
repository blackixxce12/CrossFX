//! Reading OPRA's list of headphone profiles (AGENTS.md 3.13, design R-3).
//!
//! OPRA (<https://github.com/opra-project/OPRA>) is an open community project that collects
//! headphone profiles; its data is under CC BY-SA 4.0. Its whole database is one file, an object of
//! JSON on each line, `{"type":"vendor|product|eq","id":"…","data":{…}}`. The application fetches
//! that file when the user asks for it (`crossfx-app`'s `catalogue`); here it is read and searched,
//! without the network and without the disk.
//!
//! **The file is not trusted.** It comes from a server CrossFX does not run, about data anybody may
//! propose. So nothing in it can fail the reading, only leave a record out: a line longer than
//! [`LINE_LIMIT`], one that is not JSON, a record of a kind this does not know, or one that names a
//! brand or a model the file does not have. A profile is taken whole or not at all, as one from a
//! file is (`profile_file`): a band of a kind CrossFX does not play, or a value out of its range,
//! leaves the profile out rather than play half of it. Every text is [`clean`]ed before anything
//! draws it, and the links in the data are never read into anything that could open them.
//!
//! **What is refused whole** ([`Refused`]) is a file that was cut short, or one that holds next to
//! nothing: it must not take the place of a good one.
//!
//! **Rtings' measurements are left out.** Their terms of use allow personal use only and forbid
//! building a database from them, whatever licence a collection puts on them afterwards.

use std::collections::HashMap;

use serde::Deserialize;

use crate::calibration::{FilterKind, MOST_FILTERS, ProfileFilter, ProfileSpec};

/// The largest list that is read: today's is 12.6 MB.
pub const SIZE_LIMIT: usize = 32 * 1024 * 1024;
/// The longest line that is read: today's longest is 1.6 kB.
pub const LINE_LIMIT: usize = 64 * 1024;
/// A list with fewer profiles than this is not the list: today's has over 11 000.
pub const FEWEST_PROFILES: usize = 1000;
/// The most models a search finds.
pub const MOST_FOUND: usize = 50;
/// How many profiles of one model are kept: several times what the real list has for any, so that
/// a bad list cannot fill the window's page without end.
const MOST_PROFILES: usize = 60;

/// The longest texts kept, in characters.
const MOST_NAME_CHARS: usize = 100;
const MOST_DETAIL_CHARS: usize = 160;
/// The longest ID a record may have, in bytes.
const MOST_ID_BYTES: usize = 512;

/// The author whose profiles come first in a model's list: the one most people look for.
const FIRST_AUTHOR: &str = "oratory1990";

/// Why a list is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Larger than [`SIZE_LIMIT`].
    TooLarge,
    /// Its last line is not whole, or it is not a list at all.
    Cut,
    /// It has only this many profiles that can be used: fewer than [`FEWEST_PROFILES`].
    TooFew(usize),
}

/// One profile for a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Who made it, [`clean`]ed; never empty.
    pub author: String,
    /// What else is said of it, "Measured by … • Harman target", [`clean`]ed; may be empty.
    pub details: String,
    pub preamp_db: f32,
    pub filters: Vec<ProfileFilter>,
}

/// A model of headphones, with its profiles: at least one.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// The brand and the model, [`clean`]ed; neither is empty.
    pub vendor: String,
    pub name: String,
    pub profiles: Vec<Profile>,
    /// The name, and the brand and name together, as [`letters`] has them, for the search.
    name_key: String,
    full_key: String,
}

impl Model {
    /// The brand and the model, as one name.
    #[must_use]
    pub fn full_name(&self) -> String {
        format!("{} {}", self.vendor, self.name)
    }
}

/// The list, ready to search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Catalogue {
    models: Vec<Model>,
}

/// What a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The models, by their place in [`Catalogue::model`], the best match first.
    pub models: Vec<usize>,
    /// There are more than [`MOST_FOUND`].
    pub more: bool,
}

/// What every line says first.
#[derive(Deserialize)]
struct Kind {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    id: String,
}

#[derive(Deserialize)]
struct Of<T> {
    data: T,
}

#[derive(Deserialize)]
struct VendorData {
    name: String,
}

#[derive(Deserialize)]
struct ProductData {
    vendor_id: String,
    name: String,
    /// "headphones" is all there is, and what it stands for when it is not said.
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct EqData {
    product_id: String,
    author: String,
    details: Option<String>,
    /// Read for [`is_rtings`] alone, and dropped with the record: never opened, never shown.
    link: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    parameters: Parameters,
}

#[derive(Deserialize)]
struct Parameters {
    #[serde(default)]
    gain_db: f64,
    bands: Vec<Band>,
}

#[derive(Deserialize)]
struct Band {
    #[serde(rename = "type")]
    kind: String,
    frequency: f64,
    #[serde(default)]
    gain_db: f64,
    q: Option<f64>,
}

impl Catalogue {
    /// Read the list in `bytes` (module docs).
    ///
    /// # Errors
    /// [`Refused`]: the whole list is not used.
    pub fn read(bytes: &[u8]) -> Result<Self, Refused> {
        if bytes.len() > SIZE_LIMIT {
            return Err(Refused::TooLarge);
        }
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let last = bytes
            .split(|byte| *byte == b'\n')
            .rev()
            .map(<[u8]>::trim_ascii)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        if last.len() > LINE_LIMIT || parse::<Kind>(last).is_none() {
            return Err(Refused::Cut);
        }

        // A record may stand before the one it names, so the three kinds are put together last.
        let mut vendors: HashMap<String, String> = HashMap::new();
        let mut products: HashMap<String, (String, String)> = HashMap::new();
        let mut profiles: HashMap<String, Vec<Profile>> = HashMap::new();
        for line in bytes.split(|byte| *byte == b'\n') {
            if line.len() > LINE_LIMIT {
                continue;
            }
            let Some(Kind { kind, id }) = parse(line) else {
                continue;
            };
            if id.is_empty() || id.len() > MOST_ID_BYTES {
                continue;
            }
            match kind.as_str() {
                "vendor" => {
                    if let Some(vendor) = parse::<Of<VendorData>>(line) {
                        let name = clean(&vendor.data.name, MOST_NAME_CHARS);
                        if !name.is_empty() {
                            vendors.entry(id).or_insert(name);
                        }
                    }
                }
                "product" => {
                    if let Some(Of { data }) = parse::<Of<ProductData>>(line)
                        && data.kind.is_none_or(|kind| kind == "headphones")
                    {
                        let name = clean(&data.name, MOST_NAME_CHARS);
                        if !name.is_empty() {
                            products.entry(id).or_insert((data.vendor_id, name));
                        }
                    }
                }
                "eq" => {
                    if let Some(Of { data }) = parse::<Of<EqData>>(line)
                        && let Some((product, profile)) = profile(&id, data)
                    {
                        profiles.entry(product).or_default().push(profile);
                    }
                }
                _ => {}
            }
        }

        let mut models: Vec<Model> = products
            .into_iter()
            .filter_map(|(id, (vendor, name))| {
                let mut profiles = profiles.remove(&id)?;
                let vendor = vendors.get(&vendor)?.clone();
                profiles.sort_by_cached_key(|profile| {
                    let author = profile.author.to_lowercase();
                    let details = profile.details.to_lowercase();
                    (author != FIRST_AUTHOR, author, details)
                });
                profiles.truncate(MOST_PROFILES);
                let name_key = letters(&name);
                let full_key = letters(&vendor) + &name_key;
                Some(Model {
                    vendor,
                    name,
                    profiles,
                    name_key,
                    full_key,
                })
            })
            .collect();
        let count = models.iter().map(|model| model.profiles.len()).sum();
        if count < FEWEST_PROFILES {
            return Err(Refused::TooFew(count));
        }
        // By name, and nothing of the hash maps' order left in it.
        models.sort_by_cached_key(|model| (model.full_name().to_lowercase(), model.full_name()));
        Ok(Self { models })
    }

    #[must_use]
    pub fn model(&self, index: usize) -> Option<&Model> {
        self.models.get(index)
    }

    /// How many models there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.models.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// The models whose brand and name have every word of `query`, whatever its letter case, its
    /// spaces and its signs: "hd650" and "HD 650" are the same. The model asked for exactly comes
    /// first, then those that begin with what was asked, then the others, each by name. A query
    /// without a letter or a digit finds nothing.
    #[must_use]
    pub fn search(&self, query: &str) -> Found {
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .map(letters)
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Found::default();
        }
        let whole = words.concat();
        let rank = |model: &Model| {
            if !words.iter().all(|word| model.full_key.contains(word)) {
                None
            } else if model.full_key == whole || model.name_key == whole {
                Some(0)
            } else if model.full_key.starts_with(&whole) || model.name_key.starts_with(&whole) {
                Some(1)
            } else {
                Some(2)
            }
        };
        let mut found: Vec<(u8, usize)> = self
            .models
            .iter()
            .enumerate()
            .filter_map(|(index, model)| Some((rank(model)?, index)))
            .collect();
        found.sort_unstable();
        Found {
            more: found.len() > MOST_FOUND,
            models: (found.into_iter().take(MOST_FOUND))
                .map(|(_, index)| index)
                .collect(),
        }
    }
}

fn parse<'a, T: Deserialize<'a>>(line: &'a [u8]) -> Option<T> {
    serde_json::from_slice(line).ok()
}

/// The profile of the record `id` and the product it is for, if it can be used whole.
fn profile(id: &str, data: EqData) -> Option<(String, Profile)> {
    if data.kind.is_some_and(|kind| kind != "parametric_eq") {
        return None;
    }
    let said = [
        Some(id),
        Some(data.author.as_str()),
        data.details.as_deref(),
        data.link.as_deref(),
    ];
    if said.into_iter().flatten().any(is_rtings) {
        return None;
    }
    let author = clean(&data.author, MOST_NAME_CHARS);
    let bands = &data.parameters.bands;
    if author.is_empty() || bands.is_empty() || bands.len() > MOST_FILTERS {
        return None;
    }
    let filters = bands.iter().map(filter).collect::<Option<Vec<_>>>()?;
    let preamp_db = data.parameters.gain_db as f32;
    // The ranges of the filters and of the preamp are the settings' own.
    ProfileSpec::new(&filters, preamp_db)?;
    let profile = Profile {
        author,
        details: clean(data.details.as_deref().unwrap_or(""), MOST_DETAIL_CHARS),
        preamp_db,
        filters,
    };
    Some((data.product_id, profile))
}

/// The filter of a band; `None` for a kind CrossFX does not play, or without its Q.
fn filter(band: &Band) -> Option<ProfileFilter> {
    let kind = match band.kind.as_str() {
        "peak_dip" => FilterKind::Peak,
        "low_shelf" => FilterKind::LowShelf,
        "high_shelf" => FilterKind::HighShelf,
        _ => return None,
    };
    let filter = ProfileFilter {
        kind,
        fc: band.frequency as f32,
        gain_db: band.gain_db as f32,
        q: band.q? as f32,
    };
    filter.is_valid().then_some(filter)
}

/// Whether `text` names Rtings (module docs).
fn is_rtings(text: &str) -> bool {
    text.to_ascii_lowercase().contains("rtings")
}

/// `text`'s letters and digits, in lower case.
fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `text` from the list as it may be drawn: on one line, without control characters and without
/// the invisible ones that turn the text's direction or hide in it, and no longer than `most`
/// characters.
#[must_use]
pub fn clean(text: &str, most: usize) -> String {
    let mut cleaned = String::new();
    let mut count = 0;
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = count > 0;
            continue;
        }
        if c.is_control() || is_invisible(c) {
            continue;
        }
        if count + usize::from(space) >= most {
            break;
        }
        if std::mem::take(&mut space) {
            cleaned.push(' ');
            count += 1;
        }
        cleaned.push(c);
        count += 1;
    }
    cleaned
}

/// Unicode's default-ignorable characters: directions, joiners, selectors, fillers and tags.
const fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{61C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every brand, model and curve here is made up: no data of OPRA's is in the repository.

    fn vendor(id: &str, name: &str) -> String {
        serde_json::json!({"type": "vendor", "id": id, "data": {"name": name}}).to_string()
    }

    fn product(id: &str, vendor: &str, name: &str) -> String {
        serde_json::json!({"type": "product", "id": id, "data": {
            "vendor_id": vendor, "name": name, "type": "headphones", "subtype": "over_the_ear",
        }})
        .to_string()
    }

    fn eq_with(
        id: &str,
        product: &str,
        author: &str,
        details: &str,
        bands: &serde_json::Value,
    ) -> String {
        serde_json::json!({"type": "eq", "id": id, "data": {
            "product_id": product, "author": author, "details": details,
            "link": "https://example.invalid/", "type": "parametric_eq",
            "parameters": {"gain_db": -4.5, "bands": bands},
        }})
        .to_string()
    }

    fn eq(id: &str, product: &str, author: &str, details: &str) -> String {
        let bands = serde_json::json!([
            {"type": "low_shelf", "frequency": 105, "gain_db": 4.0, "q": 0.7},
            {"type": "peak_dip", "frequency": 2400.0, "gain_db": -2.5, "q": 1.9},
            {"type": "high_shelf", "frequency": 9000, "gain_db": 1, "q": 0.7},
        ]);
        eq_with(id, product, author, details, &bands)
    }

    /// Enough models of a brand of their own for a list to be one.
    fn filler() -> Vec<String> {
        let mut lines = vec![vendor("filler", "Filler")];
        for index in 0..FEWEST_PROFILES {
            let id = format!("filler_{index}");
            lines.push(product(&id, "filler", &format!("Stopgap {index:04}")));
            lines.push(eq(&format!("{id}_eq"), &id, "Nobody", ""));
        }
        lines
    }

    fn read(lines: Vec<String>) -> Catalogue {
        let all: Vec<String> = lines.into_iter().chain(filler()).collect();
        Catalogue::read(all.join("\n").as_bytes()).expect("a list")
    }

    fn names(list: &Catalogue, query: &str) -> Vec<String> {
        (list.search(query).models.iter())
            .map(|index| list.model(*index).expect("found").full_name())
            .collect()
    }

    #[test]
    fn a_profile_is_read_with_its_model_whatever_the_order_of_the_lines() {
        let list = read(vec![
            eq(
                "a_eq",
                "acme_one",
                "AutoEQ",
                "Measured by Someone • Made-up target",
            ),
            product("acme_one", "acme", "One"),
            vendor("acme", "Acme"),
        ]);
        assert_eq!(list.len(), FEWEST_PROFILES + 1);
        let model = list.model(list.search("acme one").models[0]).unwrap();
        assert_eq!(model.full_name(), "Acme One");
        let profile = &model.profiles[0];
        assert_eq!(profile.author, "AutoEQ");
        assert_eq!(profile.details, "Measured by Someone • Made-up target");
        assert_eq!(profile.preamp_db, -4.5);
        let kinds: Vec<FilterKind> = profile.filters.iter().map(|filter| filter.kind).collect();
        assert_eq!(
            kinds,
            [
                FilterKind::LowShelf,
                FilterKind::Peak,
                FilterKind::HighShelf
            ]
        );
        assert_eq!(profile.filters[1].fc, 2400.0);
    }

    #[test]
    fn a_profile_that_cannot_play_whole_is_left_out_and_nothing_else_with_it() {
        let band = |kind: &str, hz: f64, gain: f64, q: f64| serde_json::json!({"type": kind, "frequency": hz, "gain_db": gain, "q": q});
        let good = band("peak_dip", 1000.0, -3.0, 1.0);
        let bad = [
            serde_json::json!([good, {"type": "low_pass", "frequency": 9000, "slope": 12}]),
            serde_json::json!([good, band("high_pass", 30.0, 0.0, 0.7)]),
            serde_json::json!([good, band("band_stop", 30.0, 0.0, 0.7)]),
            serde_json::json!([good, band("made_up", 30.0, 0.0, 0.7)]),
            serde_json::json!([good, {"type": "peak_dip", "frequency": 1000, "gain_db": 1}]),
            serde_json::json!([band("peak_dip", 1.0, -3.0, 1.0)]),
            serde_json::json!([band("peak_dip", 1000.0, 300.0, 1.0)]),
            serde_json::json!([band("peak_dip", 1e300, -3.0, 1.0)]),
            serde_json::json!([band("peak_dip", 1000.0, -3.0, 0.0)]),
            serde_json::json!([]),
            serde_json::json!(vec![good.clone(); MOST_FILTERS + 1]),
            serde_json::json!("none"),
        ];
        let mut lines = vec![vendor("acme", "Acme"), product("acme_one", "acme", "One")];
        for (index, bands) in bad.iter().enumerate() {
            lines.push(eq_with(
                &format!("bad_{index}"),
                "acme_one",
                "Bad",
                "",
                bands,
            ));
        }
        lines.push(eq_with(
            "full",
            "acme_one",
            "Good",
            "",
            &serde_json::json!(vec![good.clone(); MOST_FILTERS]),
        ));
        let list = read(lines);
        let model = list.model(list.search("acme").models[0]).unwrap();
        assert_eq!(model.profiles.len(), 1);
        assert_eq!(model.profiles[0].author, "Good");
        assert_eq!(model.profiles[0].filters.len(), MOST_FILTERS);
    }

    #[test]
    fn hostile_lines_are_passed_over() {
        let deep = "[".repeat(LINE_LIMIT - 1);
        let long = format!(
            r#"{{"type":"vendor","id":"long","data":{{"name":"{}"}}}}"#,
            "x".repeat(LINE_LIMIT)
        );
        let list = read(vec![
            String::new(),
            "\r".to_owned(),
            "null".to_owned(),
            "[]".to_owned(),
            "{}".to_owned(),
            "not json".to_owned(),
            deep,
            long,
            r#"{"type":"eq","id":"x"}"#.to_owned(),
            r#"{"type":"eq","id":"x","data":null}"#.to_owned(),
            r#"{"type":5,"id":"x","data":{}}"#.to_owned(),
            r#"{"type":"cable","id":"x","data":{"name":"X"}}"#.to_owned(),
            r#"{"type":"eq","id":"x","data":{"product_id":"p","author":"A","parameters":{"gain_db":1e999,"bands":[]}}}"#.to_owned(),
            vendor("", "No ID"),
            vendor(&"i".repeat(MOST_ID_BYTES + 1), "Long ID"),
            vendor("silent", "\u{200B}\n\u{202E}"),
            product("silent_one", "silent", "One"),
            eq("silent_eq", "silent_one", "A", ""),
            // No such brand; no such model; not headphones.
            product("orphan", "nobody", "Orphan"),
            eq("orphan_eq", "orphan", "A", ""),
            eq("lost_eq", "nothing", "A", ""),
            vendor("acme", "Acme"),
            r#"{"type":"product","id":"amp","data":{"vendor_id":"acme","name":"Amp","type":"amplifier"}}"#.to_owned(),
            eq("amp_eq", "amp", "A", ""),
            // A model without a profile is not listed.
            product("acme_bare", "acme", "Bare"),
        ]);
        assert_eq!(list.len(), FEWEST_PROFILES);
        // Bytes that are no UTF-8 spoil their own line alone.
        let mut bytes = b"{\"type\":\"vendor\",\"id\":\"\xFF\"}\n\xFE\xFE\n".to_vec();
        bytes.extend_from_slice(filler().join("\r\n").as_bytes());
        assert_eq!(Catalogue::read(&bytes).unwrap().len(), FEWEST_PROFILES);
        // So does a byte-order mark before the first.
        let mut marked = b"\xEF\xBB\xBF".to_vec();
        marked.extend_from_slice(filler().join("\n").as_bytes());
        marked.extend_from_slice(b"\n\n");
        assert_eq!(Catalogue::read(&marked).unwrap().len(), FEWEST_PROFILES);
    }

    #[test]
    fn a_list_cut_short_nearly_empty_or_too_large_is_refused_whole() {
        let whole = filler().join("\n");
        assert!(Catalogue::read(whole.as_bytes()).is_ok());
        let mut cut = filler();
        cut.push(vendor("acme", "Acme"));
        let cut = cut.join("\n");
        for lost in 1..40 {
            assert_eq!(
                Catalogue::read(&cut.as_bytes()[..cut.len() - lost]),
                Err(Refused::Cut),
                "{lost} bytes lost"
            );
        }
        for none in [
            &b""[..],
            b"\n\n",
            b"<html>\n<body>Log in to this network</body>\n</html>\n",
            b"\x1F\x8B\x08\x00",
        ] {
            assert_eq!(Catalogue::read(none), Err(Refused::Cut));
        }
        let mut few = filler();
        few.pop();
        assert_eq!(
            Catalogue::read(few.join("\n").as_bytes()),
            Err(Refused::TooFew(FEWEST_PROFILES - 1))
        );
        assert_eq!(
            Catalogue::read(&vec![b'\n'; SIZE_LIMIT + 1]),
            Err(Refused::TooLarge)
        );
    }

    #[test]
    fn what_was_measured_by_rtings_is_not_shown() {
        let list = read(vec![
            vendor("acme", "Acme"),
            product("acme_one", "acme", "One"),
            eq("1", "acme_one", "Rtings", ""),
            eq("2", "acme_one", "AutoEQ", "Measured by RTINGS.com • Target"),
            eq("acme_one::autoeq_rtings", "acme_one", "AutoEQ", ""),
            eq("4", "acme_one", "AutoEQ", "Measured by Someone"),
            product("acme_two", "acme", "Two"),
            eq("5", "acme_two", "AutoEQ", "Measured by Rtings"),
        ]);
        assert_eq!(names(&list, "acme"), ["Acme One"]);
        let model = list.model(list.search("acme").models[0]).unwrap();
        assert_eq!(model.profiles.len(), 1);
        assert_eq!(model.profiles[0].details, "Measured by Someone");
    }

    #[test]
    fn oratory1990_comes_first_and_the_others_by_name() {
        let list = read(vec![
            vendor("acme", "Acme"),
            product("acme_one", "acme", "One"),
            eq("1", "acme_one", "zed", ""),
            eq("2", "acme_one", "AutoEQ", "Measured by B"),
            eq("3", "acme_one", "Oratory1990", "Target"),
            eq("4", "acme_one", "AutoEQ", "Measured by A"),
        ]);
        let model = list.model(list.search("acme one").models[0]).unwrap();
        let order: Vec<(&str, &str)> = (model.profiles.iter())
            .map(|profile| (profile.author.as_str(), profile.details.as_str()))
            .collect();
        assert_eq!(
            order,
            [
                ("Oratory1990", "Target"),
                ("AutoEQ", "Measured by A"),
                ("AutoEQ", "Measured by B"),
                ("zed", ""),
            ]
        );
    }

    #[test]
    fn a_model_keeps_no_more_profiles_than_a_page_can_hold() {
        let mut lines = filler();
        lines.push(vendor("many", "Many"));
        lines.push(product("many::one", "many", "One"));
        for index in 0..=MOST_PROFILES {
            lines.push(eq(
                &format!("many::one::{index}"),
                "many::one",
                &format!("Author {index:03}"),
                "",
            ));
        }
        lines.push(eq("many::one::first", "many::one", "oratory1990", ""));
        let list = read(lines);
        let found = list.search("many one");
        let profiles = &list.model(found.models[0]).unwrap().profiles;
        assert_eq!(profiles.len(), MOST_PROFILES);
        assert_eq!(profiles[0].author, "oratory1990");
    }

    #[test]
    fn a_search_minds_no_case_no_signs_and_puts_the_exact_model_first() {
        let mut lines = vec![vendor("acme", "Acme Ünit"), vendor("hd", "HD Makers")];
        for (index, name) in ["X HD-650", "HD 650 Pro", "HD 650", "HD-65"]
            .iter()
            .enumerate()
        {
            let id = format!("acme_{index}");
            lines.push(product(&id, "acme", name));
            lines.push(eq(&format!("{id}_eq"), &id, "A", ""));
        }
        let list = read(lines);
        let expected = [
            "Acme Ünit HD 650",
            "Acme Ünit HD 650 Pro",
            "Acme Ünit X HD-650",
        ];
        for query in [
            "hd650",
            "HD 650",
            "hd-650",
            "  Hd  650 ",
            "acme hd 650",
            "650 hd",
        ] {
            let found = names(&list, query);
            assert_eq!(found.len(), 3, "{query}");
            if query != "650 hd" && query != "acme hd 650" {
                assert_eq!(found, expected, "{query}");
            }
        }
        assert_eq!(names(&list, "acme ünit hd 650")[0], "Acme Ünit HD 650");
        assert_eq!(names(&list, "ÜNIT 650").len(), 3);
        for nothing in ["", "  ", "-!?", "hd650 nothing", "\u{202E}"] {
            assert_eq!(list.search(nothing), Found::default(), "{nothing:?}");
        }
        let many = list.search("stopgap");
        assert_eq!(many.models.len(), MOST_FOUND);
        assert!(many.more);
        assert!(!list.search("hd650").more);
    }

    #[test]
    fn text_from_the_list_is_one_short_line_of_visible_characters() {
        assert_eq!(clean("  A\tB\r\n C  ", 100), "A B C");
        assert_eq!(clean("a\u{0}\u{1B}[31mb\u{7F}\u{9B}", 100), "a[31mb");
        assert_eq!(clean("\u{202E}evil\u{2066}\u{200B}\u{FEFF}", 100), "evil");
        assert_eq!(clean("\u{2028}\u{2029}", 100), "");
        assert_eq!(clean(&"é".repeat(500), 100).chars().count(), 100);
        assert_eq!(clean("ab cd", 3), "ab");
        assert_eq!(clean("Модель • 2", 100), "Модель • 2");
        let list = read(vec![
            vendor("acme", "Ac\u{202E}me\n"),
            product("acme_one", "acme", &"O".repeat(5000)),
            eq("1", "acme_one", &"A".repeat(5000), &"d ".repeat(5000)),
        ]);
        let model = list.model(list.search("acme").models[0]).unwrap();
        assert_eq!(model.vendor, "Acme");
        assert_eq!(model.name.chars().count(), MOST_NAME_CHARS);
        assert_eq!(model.profiles[0].author.chars().count(), MOST_NAME_CHARS);
        assert!(model.profiles[0].details.chars().count() <= MOST_DETAIL_CHARS);
    }
}
