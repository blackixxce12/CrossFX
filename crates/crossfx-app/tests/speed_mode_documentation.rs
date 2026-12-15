//! What the documents say about the sites the browser script leaves alone has to be what the script
//! does (review C, d5-1).
//!
//! The README, ARCHITECTURE.md and the Windows read-me once said that the script leaves "games"
//! alone. It skips three game portals (itch.io, Poki and CrazyGames), calls and web messengers by
//! host, and players that play through Web Audio or a media stream; a game on any other site whose
//! music is an `<audio>` element of ten seconds or more is slowed like any player. The documents
//! now say so, and these tests keep the portals they name in step with the script's `@exclude`
//! lines.

use std::fs;
use std::path::{Path, PathBuf};

/// The repository this test binary was built from.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

/// A file as a reader sees it: line ends and wrapping gone, one space between words.
fn words_of(relative: &str) -> String {
    let path = repo().join(relative);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The game portals the documents name and the host the script's `@exclude` lines have for each.
const PORTALS: [(&str, &str); 3] = [
    ("itch.io", "itch.io"),
    ("Poki", "poki.com"),
    ("CrazyGames", "crazygames.com"),
];

/// The bullet of a document that lists what the speed modes leave alone: from its bold lead to the
/// next bullet.
fn bullet<'a>(document: &'a str, lead: &str) -> &'a str {
    let start = document
        .find(lead)
        .unwrap_or_else(|| panic!("the bullet {lead:?} is gone"));
    let rest = &document[start..];
    let end = rest[lead.len()..]
        .find(" - **")
        .map_or(rest.len(), |at| at + lead.len());
    &rest[..end]
}

#[test]
fn the_portals_the_documents_name_are_skipped_by_the_script() {
    let script = words_of("assets/browser/crossfx.user.js.in");
    for (name, host) in PORTALS {
        assert!(
            script.contains(&format!("// @exclude *://{host}/*")),
            "the documents name {name}, but the script has no @exclude for {host}"
        );
        assert!(
            script.contains(&format!("'{host}'")),
            "the documents name {name}, but EXCLUDED_HOSTS has no {host}"
        );
    }
}

#[test]
fn the_lists_of_what_is_left_alone_name_the_portals_and_not_games_as_a_whole() {
    for (relative, lead) in [
        ("README.md", "**Whose speed is left alone:**"),
        ("ARCHITECTURE.md", "**Not covered:**"),
    ] {
        let document = words_of(relative);
        let list = bullet(&document, lead);
        for (name, _) in PORTALS {
            assert!(
                list.contains(name),
                "{relative} does not name {name}: {list}"
            );
        }
        assert!(
            list.contains("A game on any other site"),
            "{relative} does not say that a game elsewhere is slowed: {list}"
        );
        assert!(
            !list.contains("games, calls and web messengers"),
            "{relative} again says that games are left alone as a whole: {list}"
        );
    }
}

#[test]
fn no_document_says_that_the_script_leaves_games_or_a_game_alone() {
    for (relative, claims) in [
        (
            "README.md",
            &["web messengers, games,", "a web messenger, a game or"][..],
        ),
        ("ARCHITECTURE.md", &["web messengers, games)"][..]),
        (
            "packaging/windows/README.txt",
            &["web messengers, games,", "веб-мессенджеры, игры,"][..],
        ),
        (
            "docs/1.1.0-speed-modes.md",
            &["and games, calls and other tabs"][..],
        ),
    ] {
        let document = words_of(relative);
        for claim in claims {
            assert!(
                !document.contains(claim),
                "{relative} still says {claim:?}, but the script leaves only three game portals alone"
            );
        }
    }
}
