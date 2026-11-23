//! The script as the server serves it passes the userscript suite's own checks (design §8.1,
//! "script template"; WP2): filled exactly as `/install/<N>/crossfx.user.js` fills it, it is valid
//! JavaScript, its `CONFIG_JSON` parses, and the script's factory accepts that configuration
//! (not inert) under the suite's fakes.
//!
//! The Rust half always runs. The Node half runs where `NODE` names a Node.js binary (CI's `check`
//! job installs the pinned one and sets it; here, the portable one under `crossfx-build\tools\node`),
//! and otherwise says that it was skipped, unless `CROSSFX_REQUIRE_NODE=1` (CI) makes a missing
//! `NODE` a failure (review findings pa4, pb2, pc2).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crossfx_app::browser::managers::{self, ManagerStatus};
use crossfx_app::browser::port_order;
use crossfx_app::browser::script::{self, Fill, SiteLists};
use crossfx_app::browser::secrets::Secrets;

/// The check Node runs: the filled script, the suite's harness and fakes in one context, then
/// the bootstrap's own parse of `CONFIG_JSON` and the factory started with it.
const NODE_CHECK: &str = r"'use strict';
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const [filled, testsDir, expectKey] = process.argv.slice(2);
const context = vm.createContext({});
const load = (file) => vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
load(filled);
load(path.join(testsDir, 'harness.js'));
load(path.join(testsDir, 'fakes.js'));
const result = JSON.parse(vm.runInContext(`(function () {
  var config = JSON.parse(CONFIG_JSON);
  var t = boot({ config: config, server: false });
  return JSON.stringify({ inert: t.cf.debug().inert, key: config.key, rev: config.script_rev,
    ports: config.ports, events: config.events.length });
})()`, context));
if (result.inert !== '' || result.key !== expectKey || result.events !== 16) {
  process.stderr.write(JSON.stringify(result) + '\n');
  process.exit(1);
}
process.stdout.write('ok ' + JSON.stringify(result) + '\n');
";

/// The Node.js binary `NODE` names; `None`, said, when it is not set. With
/// `CROSSFX_REQUIRE_NODE=1` a missing `NODE` fails the test instead: CI must not pass by skipping.
fn node() -> Option<std::ffi::OsString> {
    let node = std::env::var_os("NODE").filter(|node| !node.is_empty());
    if node.is_none() {
        assert!(
            std::env::var("CROSSFX_REQUIRE_NODE").as_deref() != Ok("1"),
            "CROSSFX_REQUIRE_NODE=1 but NODE is not set: the served script's Node checks would not run"
        );
        eprintln!("NODE is not set: the Node half of this check was skipped");
    }
    node
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn english(key: &str) -> String {
    key.to_owned()
}

#[test]
fn the_served_script_passes_the_userscript_suites_checks() {
    let secrets = Secrets::generate().expect("random source");
    let note = script::fallback_note(managers::SCRIPTCAT_STATUS, &english);
    let ports = port_order(Some(23463));
    let filled = script::fill(&Fill {
        secrets: &secrets,
        ports: &ports,
        sites: &SiteLists::current(),
        note: &note,
    });
    assert!(!filled.contains("{CONFIG}"));
    assert!(filled.contains(secrets.key()));

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("browser-script");
    std::fs::create_dir_all(&dir).unwrap();
    let script_path = dir.join("crossfx.user.js");
    std::fs::write(&script_path, &filled).unwrap();
    let check_path = dir.join("check.js");
    std::fs::write(&check_path, NODE_CHECK).unwrap();

    let Some(node) = node() else {
        return;
    };
    // The syntax check, as scripts/browser-tests.sh runs it on the template.
    let status = Command::new(&node)
        .arg("--check")
        .arg(&script_path)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .expect("Node runs");
    assert!(status.success(), "node --check refused the served script");
    let output = Command::new(&node)
        .arg(&check_path)
        .arg(&script_path)
        .arg(repo().join("assets/browser/tests"))
        .arg(secrets.key())
        .output()
        .expect("Node runs");
    assert!(
        output.status.success(),
        "the script did not accept its configuration: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("{}", stdout.trim_end());
    assert!(stdout.starts_with("ok "), "{stdout}");
    assert!(
        stdout.contains("\"ports\":[23463,27463,21463,25463]"),
        "{stdout}"
    );
}

#[test]
fn every_scriptcat_status_gives_a_one_line_note() {
    for status in ManagerStatus::ALL {
        let note = script::fallback_note(status, &english);
        assert!(!note.contains('\n'));
        let wrapped = script::wrap_note(&note);
        assert!((3..=5).contains(&wrapped.len()));
    }
}

/// Served in any interface language, the script is still valid JavaScript (design §8.1, "script
/// template"; WP5's check of the served template): the fallback note in each interface language
/// (English and the 29 tables), filled as the server fills it, passes `node --check`. The Rust half checks that the note is
/// one comment block; the Node half runs where `NODE` is set.
#[test]
fn the_served_script_is_valid_javascript_in_every_interface_language() {
    use crossfx_core::i18n::{Catalogue, LANGUAGES};
    let secrets = Secrets::generate().expect("random source");
    let ports = port_order(None);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("browser-script-languages");
    std::fs::create_dir_all(&dir).unwrap();
    let node = node();
    for language in &LANGUAGES {
        let catalogue = Catalogue::for_language(language);
        let tr = |key: &str| {
            catalogue
                .get(key)
                .map_or_else(|| key.to_owned(), str::to_owned)
        };
        let note = script::fallback_note(managers::SCRIPTCAT_STATUS, &tr);
        let filled = script::fill(&Fill {
            secrets: &secrets,
            ports: &ports,
            sites: &SiteLists::current(),
            note: &note,
        });
        assert!(!filled.contains("{CONFIG}"), "{}", language.code);
        let header = &filled[..filled.find("==/UserScript==").expect("the header")];
        assert!(
            header
                .lines()
                .all(|line| line.trim().is_empty() || line.starts_with("//")),
            "{}: every header line is a comment",
            language.code
        );
        let Some(node) = &node else { continue };
        let path = dir.join(format!("crossfx-{}.user.js", language.code));
        std::fs::write(&path, &filled).unwrap();
        let status = Command::new(node)
            .arg("--check")
            .arg(&path)
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .expect("Node runs");
        assert!(
            status.success(),
            "node --check refused the script served in {}",
            language.code
        );
    }
}
