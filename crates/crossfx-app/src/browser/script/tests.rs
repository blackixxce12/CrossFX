//! The served script (design §8.1, "script template").

use super::*;

fn english(key: &str) -> String {
    key.to_owned()
}

fn secrets() -> Secrets {
    Secrets::generate().expect("random source")
}

fn filled_with(secrets: &Secrets, sites: &SiteLists, note: &str) -> String {
    fill(&Fill {
        secrets,
        ports: &[23463, 27463, 21463, 25463],
        sites,
        note,
    })
}

fn filled() -> String {
    let secrets = secrets();
    let note = fallback_note(managers::SCRIPTCAT_STATUS, &english);
    filled_with(&secrets, &SiteLists::current(), &note)
}

/// The metadata block of `script`, `==UserScript==` to `==/UserScript==`.
fn metadata(script: &str) -> Vec<&str> {
    let start = script.find("// ==UserScript==").expect("metadata start");
    let end = script.find("// ==/UserScript==").expect("metadata end");
    script[start..end].lines().collect()
}

/// Decode the contents of a double-quoted JavaScript string literal (the escapes JSON and the
/// filler write), refusing a raw quote, backslash at the end, or line terminator.
fn js_unescape(literal: &str) -> String {
    let mut out: Vec<u16> = Vec::new();
    let mut chars = literal.chars();
    while let Some(c) = chars.next() {
        assert!(
            !matches!(c, '"' | '\n' | '\r' | '\u{2028}' | '\u{2029}' | '<'),
            "raw {c:?} in the literal"
        );
        if c != '\\' {
            let mut buf = [0_u16; 2];
            out.extend_from_slice(c.encode_utf16(&mut buf));
            continue;
        }
        match chars.next().expect("escape") {
            '"' => out.push(u16::from(b'"')),
            '\\' => out.push(u16::from(b'\\')),
            '/' => out.push(u16::from(b'/')),
            'b' => out.push(8),
            'f' => out.push(12),
            'n' => out.push(10),
            'r' => out.push(13),
            't' => out.push(9),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                out.push(u16::from_str_radix(&hex, 16).expect("hex escape"));
            }
            other => panic!("unexpected escape {other:?}"),
        }
    }
    String::from_utf16(&out).expect("valid UTF-16")
}

/// The `CONFIG_JSON` literal's contents in `script`.
fn config_contents(script: &str) -> &str {
    let line = script
        .lines()
        .find(|line| line.starts_with("const CONFIG_JSON = \""))
        .expect("the CONFIG_JSON line");
    line.strip_prefix("const CONFIG_JSON = \"")
        .and_then(|rest| rest.strip_suffix("\";"))
        .expect("one literal on the line")
}

#[test]
fn the_template_is_pinned_to_its_revision() {
    // A template change without a new SCRIPT_REV would never reach an installed script: the
    // managers update only to a higher @version. Raise SCRIPT_REV and put the new checksum here.
    assert_eq!(
        TEMPLATE_CHECKSUM,
        (SCRIPT_REV, checksum(TEMPLATE)),
        "the template changed: raise SCRIPT_REV and pin the new checksum"
    );
}

#[test]
fn the_rooms_reflections_are_the_same_in_the_page_and_in_crossfx() {
    // The page's Room and CrossFX's own are one room: the same arrivals, the same gains.
    let start = TEMPLATE
        .find("const ROOM_REFLECTIONS = ObjectFreeze([")
        .expect("the script's table");
    let table = &TEMPLATE[start..];
    let table = &table[..table.find("]);").expect("the table's end")];
    let numbers: Vec<f64> = table
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|word| word.parse().ok())
        .collect();
    let own: Vec<f64> = crossfx_dsp::effects::hall::ROOM_REFLECTIONS
        .iter()
        .flatten()
        .flat_map(|&(ms, gain)| [ms, (f64::from(gain) * 1_000.0).round() / 1_000.0])
        .collect();
    assert_eq!(numbers, own);
}

#[test]
fn every_placeholder_is_filled() {
    let script = filled();
    for placeholder in [
        "{CONFIG}",
        "{LANG}",
        "{NAME}",
        "{DESCRIPTION}",
        "{SCRIPT_REV}",
        "{ICON_32}",
        "{FALLBACK_NOTE}",
    ] {
        assert!(!script.contains(placeholder), "{placeholder} left");
    }
    // No other `{NAME}`-shaped placeholder either.
    let bytes = script.as_bytes();
    for (at, _) in script.match_indices('{') {
        let rest = &bytes[at + 1..];
        let len = rest
            .iter()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || **b == b'_')
            .count();
        assert!(
            !(len > 1 && rest.get(len) == Some(&b'}')),
            "a placeholder left at {at}"
        );
    }
    assert!(script.contains(&format!("// @version      {SCRIPT_REV}\n")));
    assert!(script.contains("// @icon         data:image/png;base64,iVBORw0KGgo"));
}

#[test]
fn the_config_literal_carries_every_field_and_round_trips() {
    let secrets = secrets();
    let script = filled_with(&secrets, &SiteLists::current(), "a note for the reader");
    let json: serde_json::Value =
        serde_json::from_str(&js_unescape(config_contents(&script))).unwrap();
    assert_eq!(json["key"], secrets.key());
    assert_eq!(json["proof"], secrets.proof());
    assert_eq!(json["events"], secrets.events());
    assert_eq!(json["events"].as_str().unwrap().len(), 16);
    assert_eq!(
        json["ports"],
        serde_json::json!([23463, 27463, 21463, 25463])
    );
    assert_eq!(json["script_rev"], SCRIPT_REV);
    assert_eq!(
        json["sites"]["hook"],
        serde_json::json!(["open.spotify.com", "soundcloud.com", "music.apple.com"])
    );
    assert_eq!(
        json["sites"]["guard"],
        serde_json::json!(["open.spotify.com", "music.apple.com"])
    );
    assert_eq!(json["sites"]["skip"], serde_json::json!([]));
    assert_eq!(json.as_object().unwrap().len(), 6);
}

#[test]
fn hostile_values_round_trip_through_the_escaping() {
    let hostile = [
        "\"quoted\"",
        "back\\slash",
        "</script><script>alert(1)</script>",
        "line\u{2028}separator\u{2029}paragraph",
        "new\nline\rcarriage\ttab",
        "\u{0}\u{1f}\u{7f}",
        "emoji \u{1f600} and \u{e9}",
        "'single' `back`",
        "${template}",
    ];
    let sites = SiteLists {
        rev: 7,
        hook: hostile.iter().map(|s| (*s).to_owned()).collect(),
        guard: vec!["\\u003c".to_owned()],
        skip: vec!["\\".to_owned()],
    };
    let secrets = secrets();
    let script = filled_with(&secrets, &sites, "note");
    let contents = config_contents(&script);
    assert!(!contents.contains("</script"));
    let json: serde_json::Value = serde_json::from_str(&js_unescape(contents)).unwrap();
    let hook: Vec<&str> = json["sites"]["hook"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(hook, hostile);
    assert_eq!(json["sites"]["guard"][0], "\\u003c");
    assert_eq!(json["sites"]["skip"][0], "\\");
    // The literal stays on its one line.
    assert_eq!(
        script
            .lines()
            .filter(|line| line.contains("CONFIG_JSON = "))
            .count(),
        1
    );
}

#[test]
fn the_metadata_is_the_designs() {
    let script = filled();
    let meta = metadata(&script);
    assert_eq!(meta[0], "// ==UserScript==");
    assert!(meta.contains(&"// @name         CrossFX speed modes"));
    assert!(meta.contains(&"// @namespace    https://github.com/blackixxce12/CrossFX"));
    assert!(meta.contains(&"// @updateURL    none"));
    assert!(meta.contains(&"// @downloadURL  none"));
    assert!(meta.contains(&"// @run-at       document-start"));
    let connects: Vec<_> = meta
        .iter()
        .filter(|line| line.starts_with("// @connect"))
        .collect();
    assert_eq!(connects, [&"// @connect      127.0.0.1"]);
    for key in [
        "@version",
        "@description",
        "@author",
        "@license",
        "@icon",
        "@match",
        "@exclude",
        "@sandbox",
        "@inject-into",
        "@grant",
    ] {
        assert!(
            meta.iter()
                .any(|line| line.starts_with(&format!("// {key}"))),
            "{key}"
        );
    }
    for line in &meta {
        assert!(!line.contains("http://"), "{line}");
    }
}

#[test]
fn every_table_has_a_one_line_name_and_description_under_its_managers_tag() {
    let script = filled();
    let meta = metadata(&script);
    for language in &LANGUAGES[1..] {
        let tag = manager_tag(language.code);
        for key in ["@name", "@description"] {
            let prefix = format!("// {key}:{tag} ");
            let lines: Vec<_> = meta
                .iter()
                .filter(|line| line.starts_with(&prefix))
                .collect();
            assert_eq!(lines.len(), 1, "{prefix}");
            assert!(lines[0].len() > prefix.len() + 2, "{prefix} empty");
        }
    }
    assert_eq!(
        meta.iter().filter(|l| l.starts_with("// @name:")).count(),
        29
    );
    assert_eq!(manager_tag("ua"), "uk");
    assert_eq!(manager_tag("no"), "nb");
    assert_eq!(manager_tag("pt-br"), "pt-BR");
    assert_eq!(manager_tag("ba"), "bs");
    assert_eq!(manager_tag("zh-TW"), "zh-TW");
}

#[test]
fn the_fallback_note_is_three_to_five_comment_lines_in_every_language() {
    for language in &LANGUAGES {
        let catalogue = Catalogue::for_language(language);
        let lookup = |key: &str| {
            catalogue
                .get(key)
                .map_or_else(|| key.to_owned(), str::to_owned)
        };
        for status in ManagerStatus::ALL {
            let note = fallback_note(status, &lookup);
            assert!(
                !note.contains('\n') && !note.contains("*/"),
                "{}",
                language.code
            );
            assert!(!note.contains("%s"), "{}", language.code);
            let wrapped = wrap_note(&note);
            assert!(
                (3..=5).contains(&wrapped.len()),
                "{}: {wrapped:?}",
                language.code
            );
            for line in &wrapped {
                assert!(!line.is_empty() && !line.starts_with("//"), "{line:?}");
            }
        }
    }
    let script = filled();
    let lines: Vec<&str> = script.lines().collect();
    let first = lines
        .iter()
        .position(|line| *line == "// ==/UserScript==")
        .unwrap()
        + 1;
    let spdx = lines
        .iter()
        .position(|line| line.starts_with("// SPDX-License-Identifier"))
        .unwrap();
    assert!((3..=5).contains(&(spdx - first)), "{}", spdx - first);
    for line in &lines[first..spdx] {
        assert!(
            line.starts_with("// ") && !line.starts_with("// //"),
            "{line}"
        );
    }
}

#[test]
fn wrapping_keeps_every_character_and_breaks_scripts_without_spaces() {
    let text = "a".repeat(10) + " " + &"b".repeat(10) + " " + &"c".repeat(10);
    let lines = wrap_note(&text);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines.join(" "), text);
    let cjk = "字".repeat(100);
    let lines = wrap_note(&cjk);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines.concat(), cjk);
    let long = "word ".repeat(80);
    let lines = wrap_note(&long);
    assert_eq!(lines.len(), 5);
    assert_eq!(lines.join(" "), long.trim());
    assert_eq!(one_line("a\nb\rc\u{2028}d\u{2029}e"), "a b c d e");
}

#[test]
fn the_code_uses_none_of_the_forbidden_constructs_and_never_names_fxsound() {
    let script = filled();
    for forbidden in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "eval(",
        "new Function",
        "document.write",
        ".text =",
        "toString =",
        "FxSound",
    ] {
        assert!(!script.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn base64_matches_the_standard_alphabet() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
}

#[test]
fn the_script_knows_the_actions_the_keys_and_the_words_of_the_page_tools() {
    let list = |name: &str| {
        let start = TEMPLATE
            .find(&format!("const {name} = ObjectFreeze(["))
            .unwrap_or_else(|| panic!("no {name}"));
        let rest = &TEMPLATE[start..];
        let rest = &rest[rest.find('[').expect("a list") + 1..rest.find(']').expect("its end")];
        rest.split(',')
            .map(|word| word.trim().trim_matches('\'').to_owned())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        list("PAGE_ACTIONS"),
        crossfx_core::PageAction::ALL.map(crossfx_core::PageAction::key)
    );
    // The letters, the digits and the numeric pad's digits go by their pattern there.
    let signs: Vec<_> = crossfx_core::page_tools::page_codes()
        .filter(|code| {
            !code.starts_with("Key")
                && !code.starts_with("Digit")
                && !(code.starts_with("Numpad") && code.ends_with(|c: char| c.is_ascii_digit()))
        })
        .collect();
    assert_eq!(list("PAGE_SIGNS"), signs);
    assert_eq!(
        list("PAGE_WORDS"),
        super::super::api::PAGE_TEXT.map(|(name, _)| name)
    );
}
