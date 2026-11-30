//! T-R1 on a fixture (driver design rev 3 §2.5, §2.1a; fix round 1 of wave 2, pa3): runs
//! `scripts/check-no-driver-bytes.sh` in a scratch git repository against a fixture manifest whose
//! INF pins a `placed_git_blob`, the git blob id of the CRLF form the catalog signs. A file with
//! that id, tracked under a name the name rule misses (`docs/fxvad-placed.txt`), must fail the
//! check; the same tree without it passes. The bytes are made up: nothing of FxSound LLC's is read.
//!
//! It needs `git` and a POSIX `bash` (Git for Windows' own `bash.exe` on Windows, found from
//! `git --exec-path`, never WSL's), and the script itself. Where one is missing — the clean chroot
//! of a distribution's package build runs the whole workspace suite and has no `git` (Debian's
//! `override_dh_auto_test`, the PKGBUILD's `check()`, the spec's `%check`) — the test prints why
//! and passes without checking, as `browser_script`'s Node half does; `CROSSFX_REQUIRE_GIT=1`
//! (set in ci.yml's test steps) makes a missing tool a failure instead (wave 2 fix round 2, r1).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The repository's T-R1 script.
fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-no-driver-bytes.sh")
}

/// Whether `program` with `args` starts and succeeds.
fn runs(program: &Path, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The `bash` to run the script with, or why the check cannot run here.
fn tools() -> Result<PathBuf, String> {
    if !runs(Path::new("git"), &["--version"]) {
        return Err("git does not run".to_owned());
    }
    let bash = bash()?;
    if !runs(&bash, &["--version"]) {
        return Err(format!("{} does not run", bash.display()));
    }
    if !script().is_file() {
        return Err(format!("{} is not in this tree", script().display()));
    }
    Ok(bash)
}

/// What a missing tool means: a printed skip, or — with `CROSSFX_REQUIRE_GIT=1` — a failure.
fn on_missing(why: &str, require: Option<&str>) -> Result<(), String> {
    if require == Some("1") {
        Err(format!(
            "CROSSFX_REQUIRE_GIT=1 but {why}: T-R1's fixture check would not run"
        ))
    } else {
        eprintln!("{why}: T-R1's fixture check was skipped");
        Ok(())
    }
}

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
fn bash() -> Result<PathBuf, String> {
    if cfg!(windows) {
        let exec = Command::new("git")
            .arg("--exec-path")
            .output()
            .map_err(|error| format!("git --exec-path: {error}"))?;
        let exec = PathBuf::from(String::from_utf8_lossy(&exec.stdout).trim());
        // <Git>\<mingw64|ucrt64>\libexec\git-core
        let root = exec
            .ancestors()
            .nth(3)
            .ok_or_else(|| format!("git's exec path {} has no root", exec.display()))?;
        Ok(root.join("bin").join("bash.exe"))
    } else {
        Ok(PathBuf::from("bash"))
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

fn run_check(bash: &Path, dir: &Path, manifest: &Path) -> Output {
    Command::new(bash)
        .arg(script())
        .current_dir(dir)
        .env("CROSSFX_TR1_MANIFEST", manifest)
        .output()
        .expect("bash runs")
}

#[test]
fn a_missing_tool_is_a_skip_unless_required() {
    assert_eq!(on_missing("git does not run", None), Ok(()));
    assert_eq!(on_missing("git does not run", Some("0")), Ok(()));
    let required = on_missing("git does not run", Some("1")).expect_err("required");
    assert!(required.contains("git does not run"), "{required}");
}

#[test]
fn t_r1_finds_the_placed_inf_under_any_name() {
    let bash = match tools() {
        Ok(bash) => bash,
        Err(why) => {
            if let Err(failure) =
                on_missing(&why, std::env::var("CROSSFX_REQUIRE_GIT").ok().as_deref())
            {
                panic!("{failure}");
            }
            return;
        }
    };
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

    let hit = run_check(&bash, &repo, &manifest);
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
    let clean = run_check(&bash, &repo, &manifest);
    assert!(
        clean.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&clean.stdout),
        String::from_utf8_lossy(&clean.stderr)
    );
    assert!(String::from_utf8_lossy(&clean.stdout).contains("4 pinned blobs by content"));
}
