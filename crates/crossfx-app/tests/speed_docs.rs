//! The docs say of ScriptCat what `SCRIPTCAT_STATUS` says (item 3.10, design §2.1, §5.6, §8.1
//! fix r-12; the owner's answer 9.N2).
//!
//! ScriptCat is the third official manager since it passed its live checks on the owner's PC
//! (2026-12-07); the switch is one constant, `crossfx_app::browser::managers::SCRIPTCAT_STATUS`,
//! and the app's pages and the Settings tab follow it by themselves. The README, the technical
//! description (`docs/1.1.0-speed-modes.md`, and `ARCHITECTURE.md`, which item 3.11 created) and
//! the Windows README (English and Russian) are written by hand, so this test holds them to the
//! constant: each carries exactly the managers sentence and the privacy sentences of the current
//! status, and none of another status's. For `ShouldWork` and `Unsupported` the sentence ends in a
//! free text written from the recorded result ("which check failed, in which browser"): the test
//! checks the fixed part, and that some words follow it.

use std::fs;
use std::path::{Path, PathBuf};

use crossfx_app::browser::PORT_CANDIDATES;
use crossfx_app::browser::managers::{FIREFOX_PERMISSION_STEP, ManagerStatus, SCRIPTCAT_STATUS};

/// The repository this test binary was built from.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

/// A file of the tree with every run of whitespace, line breaks included, made one space: the
/// files are wrapped by hand, and a sentence may be broken anywhere.
fn flowing(relative: &str) -> String {
    let path = repo().join(relative);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a document must say for one status, in one language.
struct Sentences {
    /// The managers sentence, or its fixed part when `tail` is set.
    managers: String,
    /// The managers sentence goes on with a free text after `managers`.
    tail: bool,
    /// The privacy sentence about the port.
    listening: String,
    /// The privacy sentence about updates, naming the managers it holds for.
    updates: &'static str,
    /// The managers the Greasemonkey paragraph recommends instead (English documents only).
    instead: &'static str,
    /// Texts only another status's sentences carry, which must not be there.
    absent: Vec<&'static str>,
}

/// The four candidate ports as a sentence lists them: "27463, 21463, 23463 or 25463".
fn ports(or: &str) -> String {
    let all: Vec<String> = PORT_CANDIDATES.iter().map(u16::to_string).collect();
    let (last, rest) = all.split_last().expect("four ports");
    format!("{} {or} {last}", rest.join(", "))
}

fn english(status: ManagerStatus) -> Sentences {
    const TWO: &str = "Requires Tampermonkey or Violentmonkey (one manager per browser profile).";
    const THREE: &str =
        "Requires Tampermonkey, Violentmonkey or ScriptCat (one manager per browser profile).";
    const SHOULD_WORK: &str = "ScriptCat should work but is not officially supported:";
    const NOT_CHECKED: &str = "it has not been checked yet.";
    const UNSUPPORTED: &str = "ScriptCat is not supported:";
    const UPDATES_THREE: &str = "In Tampermonkey, Violentmonkey and ScriptCat the script never updates itself from that port.";
    const UPDATES_TWO: &str =
        "In Tampermonkey and Violentmonkey the script never updates itself from that port.";
    const INSTEAD_THREE: &str = "remove it there and use Tampermonkey, Violentmonkey or ScriptCat.";
    const INSTEAD_TWO: &str = "remove it there and use Tampermonkey or Violentmonkey.";
    let listening = format!(
        "With speed modes in use CrossFX listens on 127.0.0.1 (port {}) for its browser script; \
         nothing is reachable from the network and nothing leaves the computer.",
        ports("or")
    );
    match status {
        ManagerStatus::Official => Sentences {
            managers: THREE.to_owned(),
            tail: false,
            listening,
            updates: UPDATES_THREE,
            instead: INSTEAD_THREE,
            absent: vec![TWO, SHOULD_WORK, UNSUPPORTED, UPDATES_TWO, INSTEAD_TWO],
        },
        ManagerStatus::ShouldWork => Sentences {
            managers: format!("{TWO} {SHOULD_WORK}"),
            tail: true,
            listening,
            updates: UPDATES_THREE,
            instead: INSTEAD_TWO,
            absent: vec![THREE, NOT_CHECKED, UNSUPPORTED, UPDATES_TWO, INSTEAD_THREE],
        },
        ManagerStatus::Unsupported => Sentences {
            managers: format!("{TWO} {UNSUPPORTED}"),
            tail: true,
            listening,
            updates: UPDATES_TWO,
            instead: INSTEAD_TWO,
            absent: vec![THREE, SHOULD_WORK, UPDATES_THREE, INSTEAD_THREE],
        },
        ManagerStatus::Unchecked => Sentences {
            managers: format!("{TWO} {SHOULD_WORK} {NOT_CHECKED}"),
            tail: false,
            listening,
            updates: UPDATES_TWO,
            instead: INSTEAD_TWO,
            absent: vec![THREE, UNSUPPORTED, UPDATES_THREE, INSTEAD_THREE],
        },
    }
}

fn russian(status: ManagerStatus) -> Sentences {
    const TWO: &str = "Нужен Tampermonkey или Violentmonkey (один менеджер на профиль браузера).";
    const THREE: &str =
        "Нужен Tampermonkey, Violentmonkey или ScriptCat (один менеджер на профиль браузера).";
    const SHOULD_WORK: &str = "ScriptCat должен работать, но официально не поддерживается:";
    const NOT_CHECKED: &str = "он ещё не проверен.";
    const UNSUPPORTED: &str = "ScriptCat не поддерживается:";
    const UPDATES_THREE: &str =
        "В Tampermonkey, Violentmonkey и ScriptCat скрипт никогда не обновляется с этого порта.";
    const UPDATES_TWO: &str =
        "В Tampermonkey и Violentmonkey скрипт никогда не обновляется с этого порта.";
    let listening = format!(
        "Когда режимы скорости используются, CrossFX слушает адрес 127.0.0.1 (порт {}) для \
         своего скрипта для браузера; из сети к нему не подключиться, и ничего не уходит с \
         компьютера.",
        ports("или")
    );
    let (managers, tail, updates, absent) = match status {
        ManagerStatus::Official => (
            THREE.to_owned(),
            false,
            UPDATES_THREE,
            vec![TWO, SHOULD_WORK, UNSUPPORTED, UPDATES_TWO],
        ),
        ManagerStatus::ShouldWork => (
            format!("{TWO} {SHOULD_WORK}"),
            true,
            UPDATES_THREE,
            vec![THREE, NOT_CHECKED, UNSUPPORTED, UPDATES_TWO],
        ),
        ManagerStatus::Unsupported => (
            format!("{TWO} {UNSUPPORTED}"),
            true,
            UPDATES_TWO,
            vec![THREE, SHOULD_WORK, UPDATES_THREE],
        ),
        ManagerStatus::Unchecked => (
            format!("{TWO} {SHOULD_WORK} {NOT_CHECKED}"),
            false,
            UPDATES_TWO,
            vec![THREE, UNSUPPORTED, UPDATES_THREE],
        ),
    };
    Sentences {
        managers,
        tail,
        listening,
        updates,
        instead: "",
        absent,
    }
}

/// Every way `text` (named `name`) falls short of `sentences`.
fn shortfalls(name: &str, text: &str, sentences: &Sentences) -> Vec<String> {
    let mut wrong = Vec::new();
    match text.find(&sentences.managers) {
        None => wrong.push(format!("{name}: no {:?}", sentences.managers)),
        Some(at) if sentences.tail => {
            let after = &text[at + sentences.managers.len()..];
            let tail = after.split(". ").next().unwrap_or_default();
            if tail.split_whitespace().count() < 3 {
                wrong.push(format!(
                    "{name}: {:?} is not followed by what failed, and where",
                    sentences.managers
                ));
            }
        }
        Some(_) => {}
    }
    for sentence in [sentences.listening.as_str(), sentences.updates] {
        if !text.contains(sentence) {
            wrong.push(format!("{name}: no {sentence:?}"));
        }
    }
    if !sentences.instead.is_empty() && !text.contains(sentences.instead) {
        wrong.push(format!(
            "{name}: the Greasemonkey paragraph does not say {:?}",
            sentences.instead
        ));
    }
    for other in &sentences.absent {
        if text.contains(other) {
            wrong.push(format!(
                "{name}: {other:?} belongs to another ScriptCat status"
            ));
        }
    }
    wrong
}

/// The Windows README's two halves: English, then Russian from its own title on.
fn windows_readme() -> (String, String) {
    let text = flowing("packaging/windows/README.txt");
    let at = text
        .find("CrossFX для Windows")
        .expect("packaging/windows/README.txt has its Russian half");
    (text[..at].to_owned(), text[at..].to_owned())
}

#[test]
fn the_docs_say_of_scriptcat_what_its_status_says() {
    let english_docs = ["README.md", "docs/1.1.0-speed-modes.md", "ARCHITECTURE.md"];
    let mut wrong = Vec::new();
    for name in english_docs {
        wrong.extend(shortfalls(name, &flowing(name), &english(SCRIPTCAT_STATUS)));
    }
    let (en, ru) = windows_readme();
    let windows = Sentences {
        instead: "",
        ..english(SCRIPTCAT_STATUS)
    };
    wrong.extend(shortfalls(
        "packaging/windows/README.txt (en)",
        &en,
        &windows,
    ));
    wrong.extend(shortfalls(
        "packaging/windows/README.txt (ru)",
        &ru,
        &russian(SCRIPTCAT_STATUS),
    ));
    assert!(
        wrong.is_empty(),
        "SCRIPTCAT_STATUS is {SCRIPTCAT_STATUS:?}, and the docs disagree:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn each_status_has_sentences_of_its_own() {
    // Two statuses whose documents would both pass could not be told apart by the test above.
    for status in ManagerStatus::ALL {
        for (language, sentences) in [("en", english(status)), ("ru", russian(status))] {
            let mut document = format!(
                "{} {}{} {}",
                sentences.managers,
                if sentences.tail {
                    "in Brave the hooks are dropped. "
                } else {
                    ""
                },
                sentences.listening,
                sentences.updates
            );
            if !sentences.instead.is_empty() {
                document = format!("{document} If you installed it, {}", sentences.instead);
            }
            assert_eq!(
                shortfalls(language, &document, &sentences),
                Vec::<String>::new(),
                "{status:?}"
            );
            for other in ManagerStatus::ALL
                .into_iter()
                .filter(|&other| other != status)
            {
                let theirs = if language == "en" {
                    english(other)
                } else {
                    russian(other)
                };
                assert!(
                    !shortfalls(language, &document, &theirs).is_empty(),
                    "{language}: a document written for {status:?} passes for {other:?}"
                );
            }
        }
    }
}

#[test]
fn the_privacy_sentence_names_the_ports_the_server_tries() {
    assert_eq!(ports("or"), "27463, 21463, 23463 or 25463");
    assert_eq!(ports("или"), "27463, 21463, 23463 или 25463");
}

/// The managers parenthesis of the man page's `--speed-mode` and of the CHANGELOG entry, for one
/// status: its fixed part (for `ShouldWork` and `Unsupported` a free text follows).
fn parenthesis(status: ManagerStatus) -> &'static str {
    match status {
        ManagerStatus::Official => {
            "Tampermonkey, Violentmonkey or ScriptCat (Greasemonkey is not supported)"
        }
        ManagerStatus::ShouldWork => {
            "Tampermonkey or Violentmonkey (ScriptCat should work but is not officially supported:"
        }
        ManagerStatus::Unsupported => {
            "Tampermonkey or Violentmonkey (ScriptCat and Greasemonkey are not supported"
        }
        ManagerStatus::Unchecked => {
            "Tampermonkey or Violentmonkey (ScriptCat should work but is not officially supported \
             yet; Greasemonkey is not supported)"
        }
    }
}

/// The managers the docs file's first paragraph names, for one status.
fn intro(status: ManagerStatus) -> &'static str {
    match status {
        ManagerStatus::Official => "(Tampermonkey, Violentmonkey or ScriptCat)",
        ManagerStatus::ShouldWork | ManagerStatus::Unsupported | ManagerStatus::Unchecked => {
            "(Tampermonkey or Violentmonkey)"
        }
    }
}

/// The managers the metainfo's 1.1.0 entry names, for one status.
fn metainfo(status: ManagerStatus) -> &'static str {
    match status {
        ManagerStatus::Official => "a small script for Tampermonkey, Violentmonkey or ScriptCat,",
        ManagerStatus::ShouldWork | ManagerStatus::Unsupported | ManagerStatus::Unchecked => {
            "a small script for Tampermonkey or Violentmonkey,"
        }
    }
}

/// Every way `text` (named `name`) does not say `wanted` for the status, or says what another
/// status's `phrase` does.
fn phrase_shortfalls(
    name: &str,
    text: &str,
    phrase: fn(ManagerStatus) -> &'static str,
) -> Vec<String> {
    let wanted = phrase(SCRIPTCAT_STATUS);
    let mut wrong = Vec::new();
    if !text.contains(wanted) {
        wrong.push(format!("{name}: no {wanted:?}"));
    }
    for other in ManagerStatus::ALL {
        let theirs = phrase(other);
        if theirs != wanted && text.contains(theirs) {
            wrong.push(format!(
                "{name}: {theirs:?} belongs to ScriptCat's status {other:?}"
            ));
        }
    }
    wrong
}

#[test]
fn the_other_texts_written_by_hand_name_the_managers_of_scriptcats_status() {
    // Review ub8: the man page, the CHANGELOG, the docs file's first paragraph and the metainfo
    // state the status by hand too, and could ship still naming another status's managers.
    let mut wrong = phrase_shortfalls(
        "packaging/crossfx.1",
        &flowing("packaging/crossfx.1"),
        parenthesis,
    );
    wrong.extend(phrase_shortfalls(
        "CHANGELOG.md",
        &flowing("CHANGELOG.md"),
        parenthesis,
    ));
    let docs = fs::read_to_string(repo().join("docs/1.1.0-speed-modes.md"))
        .expect("the docs file can be read");
    let first = docs
        .split("\n\n")
        .find(|paragraph| !paragraph.trim_start().starts_with('#'))
        .expect("the docs file has a first paragraph");
    let first = first.split_whitespace().collect::<Vec<_>>().join(" ");
    wrong.extend(phrase_shortfalls(
        "docs/1.1.0-speed-modes.md (first paragraph)",
        &first,
        intro,
    ));
    let name = "packaging/io.github.blackixxce12.CrossFX.metainfo.xml";
    wrong.extend(phrase_shortfalls(name, &flowing(name), metainfo));
    assert!(
        wrong.is_empty(),
        "SCRIPTCAT_STATUS is {SCRIPTCAT_STATUS:?}, and the docs disagree:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_docs_say_what_an_official_scriptcat_needs_in_firefox_and_what_was_checked() {
    if SCRIPTCAT_STATUS != ManagerStatus::Official {
        return;
    }
    let (en, ru) = windows_readme();
    let english = "about:addons > ScriptCat > Permissions";
    let checked = "hecked in December 2026 in Brave, Microsoft Edge and Firefox Nightly";
    let mut wrong = Vec::new();
    for (name, text, permission, checked) in [
        ("README.md", flowing("README.md"), english, checked),
        (
            "ARCHITECTURE.md",
            flowing("ARCHITECTURE.md"),
            english,
            checked,
        ),
        ("packaging/windows/README.txt (en)", en, english, checked),
        (
            "packaging/windows/README.txt (ru)",
            ru,
            "about:addons > ScriptCat > «Разрешения»",
            "проверена в декабре 2026 года в Brave, Microsoft Edge и Firefox Nightly",
        ),
    ] {
        if text.contains(permission) != FIREFOX_PERMISSION_STEP {
            wrong.push(format!(
                "{name}: {permission:?} against FIREFOX_PERMISSION_STEP {FIREFOX_PERMISSION_STEP}"
            ));
        }
        if !text.contains(checked) {
            wrong.push(format!("{name}: no {checked:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{}",
        wrong.join(
            "
"
        )
    );
}

#[test]
fn each_status_has_a_parenthesis_of_its_own() {
    for status in ManagerStatus::ALL {
        for other in ManagerStatus::ALL
            .into_iter()
            .filter(|&other| other != status)
        {
            assert!(
                !parenthesis(status).contains(parenthesis(other)),
                "{status:?} {other:?}"
            );
        }
    }
}
