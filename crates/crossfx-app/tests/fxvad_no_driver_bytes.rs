//! T-R1 on a fixture (driver design rev 3 §2.5, §2.1a; fix round 1 of wave 2, pa3): runs
//! `scripts/check-no-driver-bytes.sh` in a scratch git repository against a fixture manifest whose
//! INF pins a `placed_git_blob`, the git blob id of the CRLF form the catalog signs. A file with
//! that id, tracked under a name the name rule misses (`docs/fxvad-placed.txt`), must fail the
//! check; the same tree without it passes. The bytes are made up: nothing of FxSound LLC's is read.
//!
//! It needs `git` and a POSIX `bash` (Git for Windows' own `bash.exe` on Windows, found from
//! `git --exec-path`, never WSL's).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.autocrlf=false", "-c", "core.safecrlf=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Git for Windows' `bash.exe` beside its `git`, or `bash` elsewhere.
fn bash() -> PathBuf {
    if cfg!(windows) {
        let exec = Command::new("git")
            .arg("--exec-path")
            .output()
            .expect("git --exec-path");
        let exec = PathBuf::from(String::from_utf8_lossy(&exec.stdout).trim());
        // <Git>\<mingw64|ucrt64>\libexec\git-core
        let root = exec
            .ancestors()
            .nth(3)
            .expect("git's exec path is three levels below its root");
        root.join("bin").join("bash.exe")
    } else {
        PathBuf::from("bash")
    }
}

/// The index's blob id of `path` in `dir`.
fn blob_id(dir: &Path, path: &str) -> String {
    let out = git(dir, &["ls-files", "-s", "--", path]);
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .nth(1)
        .expect("ls-files -s names the blob")
        .to_owned()
}

fn run_check(dir: &Path, manifest: &Path) -> Output {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-no-driver-bytes.sh");
    Command::new(bash())
        .arg(&script)
        .current_dir(dir)
        .env("CROSSFX_TR1_MANIFEST", manifest)
        .output()
        .expect("bash runs")
}

#[test]
fn t_r1_finds_the_placed_inf_under_any_name() {
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("t-r1-fixture");
    let _ = std::fs::remove_dir_all(&work);
    let repo = work.join("repo");
    std::fs::create_dir_all(repo.join("docs")).expect("fixture folders");
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("README"), "A fixture tree.\n").expect("a file");
    // The "placed INF": made-up CRLF text, tracked under a name the name rule misses.
    std::fs::write(
        repo.join("docs").join("fxvad-placed.txt"),
        "[Version]\r\nSignature=\"$Windows NT$\"\r\n; made up\r\n",
    )
    .expect("the fixture's placed INF");
    git(&repo, &["add", "README", "docs/fxvad-placed.txt"]);
    let placed = blob_id(&repo, "docs/fxvad-placed.txt");
    let manifest = work.join("manifest.toml");
    std::fs::write(
        &manifest,
        format!(
            "schema = 1\n\n[[file]]\nrole = \"inf\"\ngit_blob = \"{}\"\nplaced_git_blob = \"{placed}\"\n\n\
             [[file]]\nrole = \"sys\"\ngit_blob = \"{}\"\n\n[[file]]\nrole = \"cat\"\ngit_blob = \"{}\"\n\n\
             [[file]]\nrole = \"licence\"\ngit_blob = \"{}\"\n",
            "1".repeat(40),
            "2".repeat(40),
            "3".repeat(40),
            "4".repeat(40),
        ),
    )
    .expect("the fixture manifest");

    let hit = run_check(&repo, &manifest);
    let stderr = String::from_utf8_lossy(&hit.stderr);
    assert!(
        !hit.status.success(),
        "T-R1 passed a tracked placed INF:\n{stderr}"
    );
    assert!(
        stderr.contains("docs/fxvad-placed.txt is a pinned driver package blob"),
        "{stderr}"
    );

    git(&repo, &["rm", "-q", "--cached", "docs/fxvad-placed.txt"]);
    let clean = run_check(&repo, &manifest);
    assert!(
        clean.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&clean.stdout),
        String::from_utf8_lossy(&clean.stderr)
    );
    assert!(String::from_utf8_lossy(&clean.stdout).contains("4 pinned blobs by content"));
}
