//! What the packages ship, held by running the recipes themselves wherever that needs no package
//! manager: `packaging/build-tarball.sh` with a stand-in for cargo, and the `package()` function of
//! each Arch recipe in a plain bash, the way makepkg calls it. What cannot be run here — an RPM
//! build, dpkg — is read: the Fedora spec's `%files` and Debian's machine-readable `copyright`.
//!
//! Two things are held. The first is the licences. Three parts of the tree compiled into the
//! binary are not AGPL: the RNNoise code and model in `crates/crossfx-rnnoise` (BSD-3-Clause, whose
//! second clause makes reproducing the notice in the accompanying materials the condition of
//! shipping a binary), and the Noto fallback faces and the Manrope interface faces embedded in the
//! window (SIL OFL 1.1, whose second condition asks the same of each font's notice and licence).
//! 0.4.0's first packages installed only `LICENSE`, and Debian's `copyright` called every file in
//! the tree AGPL, fonts included. The second is that the tarball script packs the binary of the
//! tree it sits in: it used to build only when there was no binary at all, so a 0.3.0 left in
//! `target/release` went out under the 0.4.0 name. And the tarball's `install.sh` refuses a prefix
//! inside anyone's home folder — whoever runs it, and through `sudo`, `doas`, `pkexec` or `su`, as
//! root also in a folder that belongs to one of the people's accounts — and one whose
//! `share/crossfx` already holds what neither the tarball ships nor an earlier install put there,
//! where its copy would lay the factory presets over a user's own; over an earlier install it
//! upgrades.
//!
//! The recipes and files are read under CrossFX's names: `crossfx`, `crossfx-bin`,
//! `crossfx.spec`, `debian/crossfx.install`.

// The Linux packages' recipes, run in a POSIX shell with Unix permissions.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Output;

use crossfx_core::test_support::{ScratchDir, command};

/// The repository this test binary was built from.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    fs::read(path).unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()))
}

fn text(path: impl AsRef<Path>) -> String {
    String::from_utf8(read(path)).expect("the file is UTF-8")
}

fn write_executable(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().expect("a file has a parent")).expect("the parent is made");
    fs::write(path, contents).expect("the file is written");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("it is made executable");
}

/// What a run printed, for a failure message.
fn transcript(output: &Output) -> String {
    format!(
        "status {}\n--- stdout\n{}--- stderr\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The notices every package has to carry beside `LICENSE`, as (installed name, source): the three
/// of the tree, the three of the faces egui's `epaint_default_fonts` compiles in, and the generated
/// notices of the Rust crates compiled in.
fn notices() -> [(&'static str, PathBuf); 7] {
    [
        (
            "COPYING.rnnoise",
            repo().join("crates/crossfx-rnnoise/COPYING"),
        ),
        ("OFL.noto", repo().join("assets/fonts/OFL.txt")),
        ("OFL.manrope", repo().join("assets/fonts/OFL-Manrope.txt")),
        ("UFL.ubuntu", repo().join("assets/fonts/UFL-Ubuntu.txt")),
        ("MIT.hack", repo().join("assets/fonts/MIT-Hack.txt")),
        (
            "MIT.emoji-icons",
            repo().join("assets/fonts/MIT-emoji-icon-font.txt"),
        ),
        (
            "THIRD-PARTY-NOTICES.txt",
            repo().join("THIRD-PARTY-NOTICES.txt"),
        ),
    ]
}

/// A copy of the source tree made of links to the real one, with a `Cargo.toml` of its own (for
/// the version) and a `target/`, `dist/` and temporary directory the runs may write into. Nothing
/// a run writes can reach the repository: every directory it writes in is a real one in here.
struct Tree {
    scratch: ScratchDir,
}

/// The version the tree's `Cargo.toml` is at.
const TREE_VERSION: &str = "9.8.7";

impl Tree {
    fn new(tag: &str) -> Self {
        let scratch = ScratchDir::new(&format!("packaging-{tag}"));
        let tree = Self { scratch };
        let root = tree.root();
        let repo = repo();
        // A real directory of linked files rather than a linked directory, so that the script's
        // `cd "$(dirname "$0")/.."` lands in this tree and not in the repository.
        fs::create_dir_all(root.join("packaging")).expect("packaging/ is made");
        for entry in fs::read_dir(repo.join("packaging")).expect("packaging/ is listed") {
            let entry = entry.expect("an entry of packaging/");
            symlink(entry.path(), root.join("packaging").join(entry.file_name()))
                .expect("a packaging file is linked");
        }
        for shared in [
            "assets",
            "crates",
            "README.md",
            "ARCHITECTURE.md",
            "CHANGELOG.md",
            "NOTICE",
            "LICENSE",
            "THIRD-PARTY-NOTICES.txt",
        ] {
            symlink(repo.join(shared), root.join(shared)).expect("a source path is linked");
        }
        fs::write(
            root.join("Cargo.toml"),
            format!("[workspace.package]\nversion = \"{TREE_VERSION}\"\n"),
        )
        .expect("Cargo.toml is written");
        fs::create_dir_all(tree.scratch.join("tmp")).expect("a temporary directory is made");
        // Stands in for cargo: notes how it was called and, told a version, "builds" a binary that
        // reports it, where a real build would put it.
        write_executable(
            &tree.scratch.join("bin/cargo"),
            r#"#!/bin/sh
printf '%s | CARGO_TARGET_DIR=%s\n' "$*" "${CARGO_TARGET_DIR:-}" >> "$STUB_CARGO_LOG"
if [ -n "${STUB_BUILDS:-}" ]; then
  out="${CARGO_TARGET_DIR:-target}/release"
  mkdir -p "$out"
  printf '#!/bin/sh\necho "crossfx %s"\n# built by this run\n' "$STUB_BUILDS" > "$out/crossfx"
  chmod 755 "$out/crossfx"
fi
"#,
        );
        tree
    }

    fn root(&self) -> PathBuf {
        self.scratch.join("root")
    }

    /// Leave a binary in `target/release` that says it is `version`, as a build of another
    /// checkout would.
    fn leave_binary(&self, version: &str, marker: &str) {
        write_executable(
            &self.root().join("target/release/crossfx"),
            &format!("#!/bin/sh\necho \"crossfx {version}\"\n# {marker}\n"),
        );
    }

    /// Run `packaging/build-tarball.sh` in this tree. `builds` is the version the stand-in cargo
    /// builds, or `None` for a cargo that leaves `target/` alone; `target_dir` is a
    /// `CARGO_TARGET_DIR` the caller's shell has set.
    fn build_tarball(&self, builds: Option<&str>, target_dir: Option<&Path>) -> Output {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.scratch.join("bin")];
        paths.extend(std::env::split_paths(&path));
        let mut run = command("bash");
        run.arg(self.root().join("packaging/build-tarball.sh"))
            .current_dir(self.scratch.path())
            .env("PATH", std::env::join_paths(paths).expect("PATH is joined"))
            .env("TMPDIR", self.scratch.join("tmp"))
            .env("STUB_CARGO_LOG", self.cargo_log_path())
            .env_remove("STUB_BUILDS")
            .env_remove("CARGO_TARGET_DIR");
        if let Some(version) = builds {
            run.env("STUB_BUILDS", version);
        }
        if let Some(dir) = target_dir {
            run.env("CARGO_TARGET_DIR", dir);
        }
        run.output().expect("bash runs")
    }

    fn cargo_log_path(&self) -> PathBuf {
        self.scratch.join("cargo.log")
    }

    fn cargo_log(&self) -> String {
        fs::read_to_string(self.cargo_log_path()).unwrap_or_default()
    }

    /// The archives in `dist/`.
    fn tarballs(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.root().join("dist")) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.expect("an entry of dist/").path())
            .filter(|path| path.to_string_lossy().ends_with(".tar.gz"))
            .collect()
    }

    /// Unpack the one archive in `dist/` into `into`, without its top directory.
    fn unpack_tarball(&self, into: &Path) {
        let tarballs = self.tarballs();
        let [tarball] = tarballs.as_slice() else {
            panic!("dist/ should hold one archive, and holds {tarballs:?}");
        };
        fs::create_dir_all(into).expect("the directory to unpack into is made");
        let unpacked = command("tar")
            .arg("-xzf")
            .arg(tarball)
            .arg("--strip-components=1")
            .arg("-C")
            .arg(into)
            .output()
            .expect("tar runs");
        assert!(unpacked.status.success(), "{}", transcript(&unpacked));
    }

    /// Source `recipe` in bash and call its `package()`, as makepkg does, with `srcdir` and
    /// `startdir` as given and `pkgdir` a fresh directory, which is returned. `before` runs
    /// between the two, with the recipe's variables set and `$UNPACKED` naming `unpacked`. Also
    /// returns the recipe's `license` array.
    fn run_package(
        &self,
        recipe: &Path,
        srcdir: &Path,
        startdir: &Path,
        (before, unpacked): (&str, &Path),
    ) -> (PathBuf, Vec<String>) {
        let pkgdir = self.scratch.join("pkg");
        let script = format!(
            "set -e\nsource \"$RECIPE\"\n{before}\npackage\nprintf '%s\\n' \"${{license[@]}}\" \
             > \"$LICENSES\"\n"
        );
        let licenses = self.scratch.join("licenses.txt");
        let packaged = command("bash")
            .arg("-c")
            .arg(script)
            .current_dir(self.scratch.path())
            .env("RECIPE", recipe)
            .env("srcdir", srcdir)
            .env("startdir", startdir)
            .env("pkgdir", &pkgdir)
            .env("LICENSES", &licenses)
            .env("UNPACKED", unpacked)
            .output()
            .expect("bash runs");
        assert!(
            packaged.status.success(),
            "{}'s package() failed: {}",
            recipe.display(),
            transcript(&packaged)
        );
        let declared = text(&licenses).lines().map(str::to_owned).collect();
        (pkgdir, declared)
    }
}

/// `dir` holds `LICENSE` and every notice, each byte for byte what the tree has.
fn assert_notices_in(dir: &Path, package: &str) {
    assert_eq!(
        read(dir.join("LICENSE")),
        read(repo().join("LICENSE")),
        "{package}: {}/LICENSE is not the tree's LICENSE",
        dir.display()
    );
    for (name, source) in notices() {
        let installed = dir.join(name);
        assert!(
            installed.is_file(),
            "{package} does not install {name} ({}) into {}",
            source.display(),
            dir.display()
        );
        assert_eq!(
            read(&installed),
            read(&source),
            "{package}: {} is not {}",
            installed.display(),
            source.display()
        );
    }
}

/// `NOTICE`, the credits and the third-party components in one document, is documentation that
/// every package carries beside the README, byte for byte the tree's (the Debian packages gzip it,
/// as policy has what is over 4 KiB there).
const NOTICE: &str = "NOTICE";

/// The technical documentation, which the Linux packages carry beside the README that points to it.
const ARCHITECTURE: &str = "ARCHITECTURE.md";

/// An Arch recipe names in license=() the licences of what the binary carries besides the code of
/// the Rust crates, whose texts it installs: BSD, OFL, the Ubuntu Font Licence, MIT and Bitstream
/// Vera.
fn assert_declares_the_notices(declared: &[String], package: &str) {
    for licence in [
        "AGPL-3.0-or-later",
        "BSD-3-Clause",
        "OFL-1.1",
        "Ubuntu-font-1.0",
        "MIT",
        "Bitstream-Vera",
    ] {
        assert!(
            declared.iter().any(|declared| declared == licence),
            "{package}'s license=() is {declared:?}, without {licence}"
        );
    }
}

#[test]
fn the_tarball_script_builds_the_tree_it_sits_in_even_when_a_binary_is_already_there() {
    let tree = Tree::new("tarball-rebuilds");
    // A binary from an older checkout, and a shell that sends cargo's output somewhere else: the
    // script has to build anyway, and into the target/ it packs from.
    tree.leave_binary("0.3.0", "left by an older checkout");
    let elsewhere = tree.scratch.join("elsewhere");

    let run = tree.build_tarball(Some(TREE_VERSION), Some(&elsewhere));

    assert!(run.status.success(), "{}", transcript(&run));
    let log = tree.cargo_log();
    assert!(
        log.lines().any(|call| call.starts_with("build ")
            && call.contains("--release")
            && call.contains("--bin crossfx")),
        "the script did not build the binary; cargo was called as:\n{log}"
    );
    let unpacked = tree.scratch.join("unpacked");
    tree.unpack_tarball(&unpacked);
    let packed = text(unpacked.join("bin/crossfx"));
    assert!(
        packed.contains("built by this run") && packed.contains(TREE_VERSION),
        "the archive holds the binary that was there before the build:\n{packed}"
    );
}

#[test]
fn the_tarball_script_refuses_a_binary_that_is_not_the_trees_version() {
    let tree = Tree::new("tarball-refuses");
    tree.leave_binary("0.3.0", "left by an older checkout");

    // A build that did not replace it.
    let run = tree.build_tarball(None, None);

    assert!(
        !run.status.success(),
        "a 0.3.0 binary was packed for a {TREE_VERSION} tree: {}",
        transcript(&run)
    );
    let said = String::from_utf8_lossy(&run.stderr);
    assert!(
        said.contains("0.3.0") && said.contains(TREE_VERSION),
        "the refusal should name both versions: {}",
        transcript(&run)
    );
    assert!(
        tree.tarballs().is_empty(),
        "an archive was written anyway: {:?}",
        tree.tarballs()
    );
}

#[test]
fn the_tarball_and_the_bin_package_made_from_it_carry_the_notices_of_rnnoise_and_noto() {
    let tree = Tree::new("tarball-notices");
    let run = tree.build_tarball(Some(TREE_VERSION), None);
    assert!(run.status.success(), "{}", transcript(&run));

    // The tarball, as install.sh copies it: share/doc/crossfx.
    let unpacked = tree.scratch.join("unpacked");
    tree.unpack_tarball(&unpacked);
    assert_notices_in(&unpacked.join("share/doc/crossfx"), "the tarball");

    // crossfx-bin, which is that tarball as makepkg unpacks it into $srcdir.
    let srcdir = tree.scratch.join("src");
    let (pkgdir, declared) = tree.run_package(
        &repo().join("packaging/aur/crossfx-bin/PKGBUILD"),
        &srcdir,
        &srcdir,
        (
            "mkdir -p \"$srcdir/${_pkgname}-${pkgver}-x86_64\"\n\
             cp -a \"$UNPACKED\"/. \"$srcdir/${_pkgname}-${pkgver}-x86_64\"/",
            &unpacked,
        ),
    );
    assert_notices_in(&pkgdir.join("usr/share/licenses/crossfx"), "crossfx-bin");
    assert_declares_the_notices(&declared, "crossfx-bin");
}

/// The checksum of `crossfx-bin` is 64 hex digits, and CI holds it to its two states — zeros until
/// the release, the release's sum after it — and builds the package for real in the Arch leg.
#[test]
fn the_bin_recipe_has_one_checksum_and_ci_checks_it_and_builds_the_package() {
    let recipe = text(repo().join("packaging/aur/crossfx-bin/PKGBUILD"));
    let sums: Vec<&str> = recipe
        .lines()
        .filter_map(|line| line.strip_prefix("sha256sums="))
        .collect();
    let [sum] = sums.as_slice() else {
        panic!("one sha256sums line, not {sums:?}");
    };
    let hex = sum
        .strip_prefix("('")
        .and_then(|rest| rest.strip_suffix("')"))
        .unwrap_or_else(|| panic!("one quoted sum, not {sum}"));
    assert!(
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{hex}"
    );

    let ci = text(repo().join(".github/workflows/ci.yml"));
    for step in [
        "sh packaging/test-check-aur-sum.sh\n",
        "if: github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/heads/release/')\n        \
         run: sh packaging/check-aur-sum.sh\n",
    ] {
        assert!(ci.contains(step), "ci.yml: {step}");
    }
    let packages = text(repo().join(".github/workflows/packages.yml"));
    assert!(packages.contains("packaging/aur/crossfx-bin/PKGBUILD > \"$work/PKGBUILD\"\n"));

    let scratch = ScratchDir::new("aur-sum");
    let run = command("sh")
        .arg(repo().join("packaging/test-check-aur-sum.sh"))
        .env("CROSSFX_TEST_DIR", scratch.join("fixture"))
        .output()
        .expect("sh runs");
    assert!(run.status.success(), "{}", transcript(&run));
}

/// `dir` holds the README, `ARCHITECTURE.md` (the recipes the README points to) and `NOTICE` as
/// the tree has them.
fn assert_documents_in(dir: &Path, package: &str) {
    for name in ["README.md", ARCHITECTURE, NOTICE] {
        let installed = dir.join(name);
        assert!(
            installed.is_file(),
            "{package} does not install {name} into {}",
            dir.display()
        );
        assert_eq!(
            read(&installed),
            read(repo().join(name)),
            "{package}: {} is not the tree's {name}",
            installed.display()
        );
    }
}

#[test]
fn the_tarball_and_the_arch_packages_carry_notice_and_architecture_beside_the_readme() {
    let tree = Tree::new("notice-file");
    let run = tree.build_tarball(Some(TREE_VERSION), None);
    assert!(run.status.success(), "{}", transcript(&run));
    let unpacked = tree.scratch.join("unpacked");
    tree.unpack_tarball(&unpacked);
    assert_documents_in(&unpacked.join("share/doc/crossfx"), "the tarball");

    // crossfx-bin copies everything the tarball keeps in share/doc/crossfx into the package's
    // documentation folder.
    let srcdir = tree.scratch.join("src");
    let (pkgdir, _) = tree.run_package(
        &repo().join("packaging/aur/crossfx-bin/PKGBUILD"),
        &srcdir,
        &srcdir,
        (
            "mkdir -p \"$srcdir/${_pkgname}-${pkgver}-x86_64\"\n\
             cp -a \"$UNPACKED\"/. \"$srcdir/${_pkgname}-${pkgver}-x86_64\"/",
            &unpacked,
        ),
    );
    assert_documents_in(&pkgdir.join("usr/share/doc/crossfx"), "crossfx-bin");

    // The Arch package built from the tree.
    let tree = Tree::new("notice-file-arch");
    tree.leave_binary(TREE_VERSION, "built from this tree");
    let startdir = tree.root().join("packaging");
    let (pkgdir, _) = tree.run_package(
        &startdir.join("PKGBUILD"),
        &tree.scratch.join("src"),
        &startdir,
        ("", Path::new("")),
    );
    assert_documents_in(&pkgdir.join("usr/share/doc/crossfx"), "packaging/PKGBUILD");
}

#[test]
fn the_fedora_and_debian_packages_carry_notice_and_architecture_beside_the_readme() {
    let spec = text(repo().join("packaging/fedora/crossfx.spec"));
    let files = spec_section(&spec, "%files");
    let docs = text(repo().join("packaging/debian/crossfx.docs"));
    let script = text(repo().join("packaging/build-deb.sh"));
    for name in ["README.md", ARCHITECTURE, NOTICE] {
        assert!(
            files
                .iter()
                .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["%doc", name]),
            "the spec's %files has no `%doc {name}`"
        );
        assert!(
            docs.lines().any(|line| line.trim() == name),
            "debian/crossfx.docs does not install {name}"
        );
        assert!(
            script.contains(&format!(
                "gzip -9nc \"$REPO/{name}\" > \"$DOCDIR/{name}.gz\""
            )),
            "packaging/build-deb.sh does not gzip {name} into the package's doc folder"
        );
    }
    let copyright = text(repo().join("packaging/debian/copyright"));
    assert!(
        words(&copyright)
            .join(" ")
            .contains("/usr/share/doc/crossfx/NOTICE.gz"),
        "debian/copyright does not say where NOTICE is installed"
    );
}

#[test]
fn the_arch_package_installs_the_notices_of_rnnoise_and_noto_beside_its_licence() {
    let tree = Tree::new("arch-notices");
    tree.leave_binary(TREE_VERSION, "built from this tree");
    let startdir = tree.root().join("packaging");

    let (pkgdir, declared) = tree.run_package(
        &startdir.join("PKGBUILD"),
        &tree.scratch.join("src"),
        &startdir,
        ("", Path::new("")),
    );

    assert_notices_in(
        &pkgdir.join("usr/share/licenses/crossfx"),
        "packaging/PKGBUILD",
    );
    assert_declares_the_notices(&declared, "packaging/PKGBUILD");
}

/// The body of the spec section that starts with `header` (`%install`, `%files`): up to the next
/// line that starts a section.
fn spec_section<'a>(spec: &'a str, header: &str) -> Vec<&'a str> {
    const SECTIONS: [&str; 10] = [
        "%prep",
        "%build",
        "%install",
        "%check",
        "%post",
        "%preun",
        "%postun",
        "%files",
        "%changelog",
        "%description",
    ];
    spec.lines()
        .skip_while(|line| line.trim_end() != header)
        .skip(1)
        .take_while(|line| {
            !SECTIONS
                .iter()
                .any(|section| line.split_whitespace().next() == Some(section))
        })
        .collect()
}

#[test]
fn the_fedora_package_ships_the_notices_of_rnnoise_and_noto_as_licence_files() {
    let spec = text(repo().join("packaging/fedora/crossfx.spec"));
    let install = spec_section(&spec, "%install");
    let files = spec_section(&spec, "%files");
    for (name, source) in notices() {
        let source = source
            .strip_prefix(repo())
            .expect("the notice is in the tree")
            .display()
            .to_string();
        // Under its own name, so that it does not land in %{_licensedir} as a bare COPYING. A file
        // that already has the name it is installed under (THIRD-PARTY-NOTICES.txt) needs no
        // copy: `%license` takes it from the source tree as it is.
        assert!(
            source == name
                || install.iter().any(|line| {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    words.first() == Some(&"cp")
                        && words.contains(&source.as_str())
                        && words.last() == Some(&name)
                }),
            "the spec's %install does not copy {source} to {name}"
        );
        assert!(
            files
                .iter()
                .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["%license", name]),
            "the spec's %files has no `%license {name}`"
        );
    }
}

/// One paragraph of a machine-readable debian/copyright: its fields, continuation lines joined
/// with newlines (a lone `.` is an empty line).
struct Paragraph(Vec<(String, String)>);

impl Paragraph {
    fn field(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.as_str())
    }
}

fn dep5(copyright: &str) -> Vec<Paragraph> {
    let mut paragraphs = Vec::new();
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in copyright.lines().chain([""]) {
        if line.trim().is_empty() {
            if !fields.is_empty() {
                paragraphs.push(Paragraph(std::mem::take(&mut fields)));
            }
        } else if let Some(continued) = line.strip_prefix(' ') {
            let (_, value) = fields.last_mut().expect("a continuation follows a field");
            value.push('\n');
            if continued.trim() != "." {
                value.push_str(continued);
            }
        } else {
            let (name, value) = line.split_once(':').expect("a field has a colon");
            fields.push((name.to_owned(), value.trim().to_owned()));
        }
    }
    paragraphs
}

/// A DEP-5 `Files:` pattern: `*` is any run of characters, `/` included, and `?` any one.
fn matches(pattern: &[u8], path: &[u8]) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => {
            matches(rest, path) || (!path.is_empty() && matches(pattern, &path[1..]))
        }
        (Some((b'?', rest)), Some((_, tail))) => matches(rest, tail),
        (Some((expected, rest)), Some((found, tail))) => expected == found && matches(rest, tail),
        _ => false,
    }
}

/// The licence debian/copyright gives `path`: that of the last `Files:` paragraph that matches
/// it, which is how the format resolves overlaps.
fn licence_of<'a>(paragraphs: &'a [Paragraph], path: &str) -> &'a str {
    paragraphs
        .iter()
        .rev()
        .find(|paragraph| {
            paragraph.field("Files").is_some_and(|files| {
                files
                    .split_whitespace()
                    .any(|pattern| matches(pattern.as_bytes(), path.as_bytes()))
            })
        })
        .and_then(|paragraph| paragraph.field("License"))
        .map(|licence| licence.lines().next().unwrap_or_default())
        .unwrap_or_else(|| panic!("no Files paragraph of debian/copyright covers {path}"))
}

/// Every file under `dir`, as a path relative to the repository.
fn files_under(dir: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![repo().join(dir)];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("the directory is listed") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path.strip_prefix(repo()).expect("under the repository");
                found.push(relative.display().to_string());
            }
        }
    }
    found.sort();
    found
}

#[test]
fn debian_copyright_gives_the_fonts_and_the_vendored_crates_the_licences_they_carry() {
    let copyright = text(repo().join("packaging/debian/copyright"));
    let paragraphs = dep5(&copyright);

    let mut wrong = Vec::new();
    let mut expect = |path: &str, licence: &str| {
        let found = licence_of(&paragraphs, path);
        if found != licence {
            wrong.push(format!("{path}: {found}, should be {licence}"));
        }
    };
    for path in files_under("crates/crossfx-rnnoise") {
        expect(&path, "BSD-3-Clause");
    }
    for path in files_under("crates/sonora-aec3") {
        expect(&path, "BSD-3-Clause-WebRTC");
    }
    for path in files_under("assets/fonts") {
        let name = path.rsplit('/').next().expect("a file name");
        if name.starts_with("Noto")
            || name == "OFL.txt"
            || name.starts_with("Manrope-")
            || name == "OFL-Manrope.txt"
        {
            expect(&path, "OFL-1.1");
        } else if name == "UFL-Ubuntu.txt" {
            expect(&path, "Ubuntu-font-1.0");
        } else if name == "MIT-Hack.txt" {
            expect(&path, "Hack");
        } else if name == "MIT-emoji-icon-font.txt" {
            expect(&path, "Expat");
        } else {
            expect(&path, "a licence this test has been told of");
        }
    }
    // And CrossFX itself is still the AGPL.
    expect("crates/crossfx-dsp/src/lib.rs", "AGPL-3.0-or-later");
    // But for the parts ported from unveil-eq, which keep their author's licence beside it.
    for path in files_under("crates/crossfx-dsp/src/tuning") {
        expect(&path, "AGPL-3.0-or-later and Expat");
    }
    expect("assets/presets/Input/Broadcaster.toml", "AGPL-3.0-or-later");
    expect("debian/rules", "AGPL-3.0-or-later");

    assert!(
        wrong.is_empty(),
        "debian/copyright says:\n{}",
        wrong.join("\n")
    );

    // Every licence a Files paragraph names has its text: in the paragraph, or in a License
    // paragraph of its own.
    for paragraph in paragraphs.iter().filter(|p| p.field("Files").is_some()) {
        let licence = paragraph
            .field("License")
            .expect("a Files paragraph has a License");
        let names = licence.lines().next().unwrap_or_default();
        let inline = licence.lines().count() > 1;
        // Files under two licences at once name both, joined by "and", and need the text of each.
        for name in names.split(" and ") {
            let standalone = paragraphs.iter().any(|other| {
                other.field("Files").is_none()
                    && other.field("License").is_some_and(|text| {
                        text.lines().next() == Some(name) && text.lines().count() > 1
                    })
            });
            assert!(
                inline || standalone,
                "debian/copyright names {name} without its text"
            );
        }
    }
}

/// The text of a licence, whitespace aside, for comparing a copy with its source.
fn words(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

#[test]
fn debian_copyright_reproduces_the_rnnoise_notice_and_the_ofl_word_for_word() {
    let copyright = text(repo().join("packaging/debian/copyright"));
    let paragraphs = dep5(&copyright);
    let standalone = |name: &str| -> String {
        let licence = paragraphs
            .iter()
            .filter(|paragraph| paragraph.field("Files").is_none())
            .filter_map(|paragraph| paragraph.field("License"))
            .find(|licence| licence.lines().next() == Some(name))
            .unwrap_or_else(|| panic!("debian/copyright has no License: {name} paragraph"));
        licence
            .split_once('\n')
            .map(|(_, text)| text)
            .unwrap_or_default()
            .to_owned()
    };

    // BSD-3-Clause: the conditions and disclaimer of the vendored COPYING, and every holder it
    // names on the rnnoise paragraph's Copyright.
    let copying = text(repo().join("crates/crossfx-rnnoise/COPYING"));
    let (holders, conditions) = copying
        .split_once("Redistribution and use")
        .expect("COPYING states its conditions");
    assert_eq!(
        words(&standalone("BSD-3-Clause")),
        words(&format!("Redistribution and use{conditions}")),
        "debian/copyright's BSD-3-Clause text is not crates/crossfx-rnnoise/COPYING's"
    );
    let rnnoise = paragraphs
        .iter()
        .find(|paragraph| paragraph.field("Files") == Some("crates/crossfx-rnnoise/*"))
        .expect("debian/copyright has a crates/crossfx-rnnoise/* paragraph");
    let named = rnnoise.field("Copyright").unwrap_or_default();
    for holder in holders
        .lines()
        .filter_map(|line| line.strip_prefix("Copyright (c) "))
    {
        let (years, who) = holder.split_once(", ").expect("years, then the holder");
        assert!(
            named
                .lines()
                .any(|line| line.trim() == format!("{years} {who}")),
            "the rnnoise paragraph's Copyright does not name {years} {who}"
        );
    }

    // OFL-1.1: the licence as assets/fonts/OFL.txt carries it, from its first rule down.
    let ofl = text(repo().join("assets/fonts/OFL.txt"));
    let licence = &ofl[ofl
        .find("-----------------------------------------------------------\nSIL OPEN FONT")
        .expect("OFL.txt carries the licence")..];
    assert_eq!(
        words(&standalone("OFL-1.1")),
        words(licence),
        "debian/copyright's OFL-1.1 text is not assets/fonts/OFL.txt's"
    );
    // Manrope's upstream notice carries the same licence, so the one paragraph serves both.
    let manrope = text(repo().join("assets/fonts/OFL-Manrope.txt"));
    let manrope_licence = &manrope[manrope
        .find("-----------------------------------------------------------\nSIL OPEN FONT")
        .expect("OFL-Manrope.txt carries the licence")..];
    assert_eq!(
        words(manrope_licence),
        words(licence),
        "assets/fonts/OFL-Manrope.txt's licence is not the OFL 1.1 of OFL.txt"
    );

    // The three faces of egui's epaint_default_fonts: each notice file whole, bar the lines of
    // UFL-Ubuntu.txt that say whose face it is, ahead of the licence's own rule.
    let ufl = text(repo().join("assets/fonts/UFL-Ubuntu.txt"));
    let ufl_licence = &ufl[ufl
        .find("-------------------------------\nUBUNTU FONT LICENCE")
        .expect("UFL-Ubuntu.txt carries the licence")..];
    assert_eq!(
        words(&standalone("Ubuntu-font-1.0")),
        words(ufl_licence),
        "debian/copyright's Ubuntu-font-1.0 text is not assets/fonts/UFL-Ubuntu.txt's"
    );
    assert!(
        ufl.contains("Copyright 2011 Canonical Ltd."),
        "assets/fonts/UFL-Ubuntu.txt does not name Ubuntu's copyright holder"
    );
    for (name, file) in [
        ("Hack", "MIT-Hack.txt"),
        ("Expat", "MIT-emoji-icon-font.txt"),
    ] {
        let notice = text(repo().join("assets/fonts").join(file));
        assert_eq!(
            words(&standalone(name)),
            words(&notice),
            "debian/copyright's {name} text is not assets/fonts/{file}'s"
        );
    }
}

#[test]
fn the_tree_carries_manropes_notice_and_no_gilroy() {
    // Gilroy is Radomir Tinkov's commercial typeface: CrossFX neither ships nor downloads it, and
    // the window uses it only when the user adds files they licensed (crossfx-app's `fonts`).
    let notice = text(repo().join("assets/fonts/OFL-Manrope.txt"));
    assert!(
        notice.starts_with("Copyright 2018 The Manrope Project Authors"),
        "{notice:.80}"
    );
    let fonts = files_under("assets/fonts");
    for face in ["Regular", "SemiBold", "Bold"] {
        let path = format!("assets/fonts/Manrope-{face}.ttf");
        assert!(fonts.contains(&path), "{path} is not in the tree");
    }
    let gilroy: Vec<String> = files_under("assets")
        .into_iter()
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap_or_default().to_lowercase();
            name.contains("gilroy") && (name.ends_with(".ttf") || name.ends_with(".otf"))
        })
        .collect();
    assert!(gilroy.is_empty(), "Gilroy files in the tree: {gilroy:?}");
}

#[test]
fn the_noto_notice_covers_every_noto_face_in_the_tree() {
    let notice = text(repo().join("assets/fonts/OFL.txt"));
    for path in files_under("assets/fonts") {
        let name = path.rsplit('/').next().expect("a file name");
        if !name.starts_with("Noto") {
            continue;
        }
        // NotoSansKR-Bold.otf is covered by "NotoSansKR-*.otf".
        let (family, rest) = name.split_once('-').expect("family-weight.extension");
        let extension = rest.rsplit('.').next().expect("an extension");
        let pattern = format!("{family}-*.{extension}");
        assert!(
            notice.contains(&pattern),
            "assets/fonts/OFL.txt does not give the notice of {name} (no {pattern} in it)"
        );
    }
}

/// The application icon's one name: the application id, which the desktop entry's `Icon=` names
/// and every notification is sent with (`crates/crossfx-app/src/notify.rs`). A notification
/// daemon resolves it through the icon theme: an icon no package shipped under it had Noctalia log
/// "theme icon not found" for each notice.
const NOTIFICATION_ICON: &str = crossfx_app::tray::APP_ID;

/// Each file of the application icon under `share/icons/hicolor`, as (path there, source in the
/// tree): CrossFX's icon drawn at every size of `crossfx_app::icon::SIZES`, and the drawing itself
/// as the scalable icon.
fn application_icons() -> Vec<(String, String)> {
    crossfx_app::icon::SIZES
        .iter()
        .map(|size| {
            (
                format!("{size}x{size}/apps/{NOTIFICATION_ICON}.png"),
                format!("assets/icons/apps/crossfx-{size}.png"),
            )
        })
        .chain([(
            format!("scalable/apps/{NOTIFICATION_ICON}.svg"),
            "assets/icons/apps/crossfx.svg".to_owned(),
        )])
        .collect()
}

/// `share` holds the application icon at every size under its one name, the application id, byte
/// for byte the tree's file, and no other file of it.
fn assert_notification_icon_in(share: &Path, package: &str) {
    let hicolor = share.join("icons/hicolor");
    let expected = application_icons();
    for (path, source) in &expected {
        let installed = hicolor.join(path);
        assert!(
            installed.is_file(),
            "{package} does not install {}",
            installed.display()
        );
        assert_eq!(
            read(&installed),
            read(repo().join(source)),
            "{package}: {} is not {source}",
            installed.display()
        );
    }
    // Nothing else under the application id: a size the icon no longer has, or the bars of old.
    let mut found = Vec::new();
    for size in fs::read_dir(&hicolor).expect("share/icons/hicolor is listed") {
        let size = size.expect("an entry of share/icons/hicolor").file_name();
        let Ok(apps) = fs::read_dir(hicolor.join(&size).join("apps")) else {
            continue;
        };
        for icon in apps {
            let name = icon.expect("an icon").file_name();
            found.push(format!(
                "{}/apps/{}",
                size.to_string_lossy(),
                name.to_string_lossy()
            ));
        }
    }
    found.sort();
    let mut wanted: Vec<String> = expected.into_iter().map(|(path, _)| path).collect();
    wanted.sort();
    assert_eq!(found, wanted, "{package}: the application icons");
}

/// The shell commands of a script or a spec section, each with its `\` continuations joined into
/// one line of words.
fn shell_commands<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut current = String::new();
    for line in lines {
        let line = line.trim();
        match line.strip_suffix('\\') {
            Some(start) => {
                current.push_str(start);
                current.push(' ');
            }
            None => {
                current.push_str(line);
                commands.push(current.split_whitespace().map(str::to_owned).collect());
                current.clear();
            }
        }
    }
    commands
}

/// Whether one of `commands` is an `install` of a file whose path ends in `source` to a path that
/// ends in `destination`.
fn installs(commands: &[Vec<String>], source: &str, destination: &str) -> bool {
    commands.iter().any(|words| {
        words.first().map(String::as_str) == Some("install")
            && words
                .iter()
                .any(|word| word.trim_matches('"').ends_with(source))
            && words
                .last()
                .is_some_and(|word| word.trim_matches('"').ends_with(destination))
    })
}

#[test]
fn the_tarball_and_the_bin_package_made_from_it_install_the_notification_icon_under_the_application_id()
 {
    let tree = Tree::new("tarball-icon");
    let run = tree.build_tarball(Some(TREE_VERSION), None);
    assert!(run.status.success(), "{}", transcript(&run));

    let unpacked = tree.scratch.join("unpacked");
    tree.unpack_tarball(&unpacked);
    assert_notification_icon_in(&unpacked.join("share"), "the tarball");

    let srcdir = tree.scratch.join("src");
    let (pkgdir, _) = tree.run_package(
        &repo().join("packaging/aur/crossfx-bin/PKGBUILD"),
        &srcdir,
        &srcdir,
        (
            "mkdir -p \"$srcdir/${_pkgname}-${pkgver}-x86_64\"\n\
             cp -a \"$UNPACKED\"/. \"$srcdir/${_pkgname}-${pkgver}-x86_64\"/",
            &unpacked,
        ),
    );
    assert_notification_icon_in(&pkgdir.join("usr/share"), "crossfx-bin");
}

#[test]
fn the_arch_package_installs_the_notification_icon_under_the_application_id() {
    let tree = Tree::new("arch-icon");
    tree.leave_binary(TREE_VERSION, "built from this tree");
    let startdir = tree.root().join("packaging");

    let (pkgdir, _) = tree.run_package(
        &startdir.join("PKGBUILD"),
        &tree.scratch.join("src"),
        &startdir,
        ("", Path::new("")),
    );

    assert_notification_icon_in(&pkgdir.join("usr/share"), "packaging/PKGBUILD");
}

#[test]
fn the_fedora_package_installs_and_lists_the_notification_icon_under_the_application_id() {
    let spec = text(repo().join("packaging/fedora/crossfx.spec"));
    let install = shell_commands(spec_section(&spec, "%install"));
    let files = spec_section(&spec, "%files");
    for (icon, source) in application_icons() {
        let path = format!("%{{_datadir}}/icons/hicolor/{icon}");
        assert!(
            installs(&install, &source, &path),
            "the spec's %install does not install {source} as {path}"
        );
        assert!(
            files.iter().any(|line| line.trim() == path),
            "the spec's %files does not list {path}"
        );
    }
}

/// Both Debian builds put the notices of the Rust crates in `/usr/share/doc/crossfx`, gzipped as
/// policy has what is over 4 KiB there (`debian/crossfx.docs` for `dh_installdocs` and
/// `dh_compress`, the hand-rolled builder's own `gzip`), and `debian/copyright` says where they
/// are, since no package of this tree ships them as a `copyright` stanza.
#[test]
fn both_debian_builds_install_the_notices_of_the_crates_and_copyright_says_where() {
    let docs = text(repo().join("packaging/debian/crossfx.docs"));
    assert!(
        docs.lines()
            .any(|line| line.trim() == "THIRD-PARTY-NOTICES.txt"),
        "debian/crossfx.docs does not install THIRD-PARTY-NOTICES.txt"
    );
    let script = text(repo().join("packaging/build-deb.sh"));
    assert!(
        script.contains(
            "gzip -9nc \"$REPO/THIRD-PARTY-NOTICES.txt\" > \"$DOCDIR/THIRD-PARTY-NOTICES.txt.gz\""
        ),
        "packaging/build-deb.sh does not gzip THIRD-PARTY-NOTICES.txt into the package's doc folder"
    );
    let copyright = text(repo().join("packaging/debian/copyright"));
    assert!(
        words(&copyright)
            .join(" ")
            .contains("/usr/share/doc/crossfx/THIRD-PARTY-NOTICES.txt.gz"),
        "debian/copyright does not say where THIRD-PARTY-NOTICES.txt is installed"
    );
}

#[test]
fn both_debian_builds_install_the_notification_icon_under_the_application_id() {
    for recipe in ["packaging/debian/rules", "packaging/build-deb.sh"] {
        let commands = shell_commands(text(repo().join(recipe)).lines());
        for (icon, source) in application_icons() {
            let path = format!("/usr/share/icons/hicolor/{icon}");
            assert!(
                installs(&commands, &source, &path),
                "{recipe} does not install {source} as {path}"
            );
        }
    }
    // debian/rules installs into debian/tmp; the .install file is what moves it into the package.
    let moved = text(repo().join("packaging/debian/crossfx.install"));
    assert!(
        moved
            .lines()
            .any(|line| line.trim() == "usr/share/icons/hicolor"),
        "crossfx.install does not carry usr/share/icons/hicolor into the package"
    );
}

/// The tarball's `install.sh` (`packaging/build-tarball.sh` writes it), unpacked from an archive
/// of this tree, and folders of the run's own beside it.
struct Installer {
    tree: Tree,
    unpacked: PathBuf,
}

impl Installer {
    fn new(tag: &str) -> Self {
        let tree = Tree::new(tag);
        let run = tree.build_tarball(Some(TREE_VERSION), None);
        assert!(run.status.success(), "{}", transcript(&run));
        let unpacked = tree.scratch.join("unpacked");
        tree.unpack_tarball(&unpacked);
        Self { tree, unpacked }
    }

    fn script(&self) -> PathBuf {
        self.unpacked.join("install.sh")
    }

    /// A folder of the run's own in the scratch directory, made, by the path the shell resolves
    /// it to.
    fn dir(&self, name: &str) -> PathBuf {
        let dir = self.tree.scratch.join(name);
        fs::create_dir_all(&dir).expect("the folder is made");
        dir.canonicalize().expect("the folder resolves")
    }
}

/// A line of the password database: `name`, with the uid `uid` and the home `home`.
fn account(name: &str, uid: u32, home: &Path) -> String {
    format!("{name}:x:{uid}:{uid}::{}:/bin/sh", home.display())
}

/// What the shell `install.sh` runs in says: the home, the data home, the user `sudo`, `doas` or
/// `pkexec` was run by, and what the stand-ins for `getent`, `id` and `ls` put first on `PATH`
/// answer. Of these, nothing of the test's own environment reaches it, and nothing of the
/// machine's own password database or owners either. The machine's `/etc/login.defs` is read as
/// it is: the people's accounts here have uids from 1000 up, none below any distribution's
/// `UID_MIN`, and the system account's, 33, is below all of them.
struct Shell<'a> {
    home: &'a Path,
    data_home: Option<&'a Path>,
    /// `SUDO_USER`, `DOAS_USER` or `PKEXEC_UID`, and its value.
    invoker: Option<(&'a str, &'a str)>,
    /// The accounts `getent passwd` lists.
    listed: Vec<String>,
    /// Accounts `getent passwd <name or uid>` finds that the list leaves out, as a directory
    /// service with its enumeration off does.
    unlisted: Vec<String>,
    /// Whether `id -u` says 0 and `$USER` is root; otherwise they say 1000 and someone.
    root: bool,
    /// The folders `ls -ldn` says belong to a uid other than root's, which owns every other one.
    owners: Vec<(&'a Path, u32)>,
}

impl<'a> Shell<'a> {
    /// A user's own shell, with `home` as `$HOME` and no account in the password database.
    fn of(home: &'a Path) -> Self {
        Self {
            home,
            data_home: None,
            invoker: None,
            listed: Vec::new(),
            unlisted: Vec::new(),
            root: false,
            owners: Vec::new(),
        }
    }
}

impl Installer {
    /// `sh install.sh <prefix>`, as a user runs it from the unpacked tarball, in `shell`.
    fn run(&self, prefix: &Path, shell: &Shell<'_>) -> Output {
        let stand_ins = self.dir("stand-ins");
        fs::write(stand_ins.join("listed"), shell.listed.join("\n") + "\n")
            .expect("the listed accounts are written");
        fs::write(stand_ins.join("unlisted"), shell.unlisted.join("\n") + "\n")
            .expect("the unlisted accounts are written");
        write_executable(
            &stand_ins.join("getent"),
            &format!(
                "#!/bin/sh\n[ \"$1\" = passwd ] || exit 1\n\
                 if [ \"$#\" -eq 1 ]; then cat '{dir}/listed'; exit 0; fi\n\
                 awk -F: -v key=\"$2\" '$1 == key || $3 == key {{ print; found = 1 }} \
                 END {{ exit found ? 0 : 2 }}' '{dir}/listed' '{dir}/unlisted'\n",
                dir = stand_ins.display()
            ),
        );
        // Whoever runs the tests, root in a container included, the script sees the user the
        // shell is of.
        let (uid, user) = if shell.root {
            (0, "root")
        } else {
            (1000, "someone")
        };
        write_executable(
            &stand_ins.join("id"),
            &format!(
                "#!/bin/sh\ncase \"$1\" in -u) echo {uid} ;; -un) echo {user} ;; *) exit 1 ;; \
                 esac\n"
            ),
        );
        // `ls -ldn -- <folder>`, the one way install.sh asks who owns a folder: the uid the shell
        // gives that folder, root's by default.
        let owners: String = shell
            .owners
            .iter()
            .map(|(folder, uid)| format!("{}\t{uid}\n", folder.display()))
            .collect();
        fs::write(stand_ins.join("owners"), owners).expect("the owners are written");
        write_executable(
            &stand_ins.join("ls"),
            &format!(
                "#!/bin/sh\n[ \"$1\" = -ldn ] && [ \"$2\" = -- ] || exit 1\n\
                 uid=$(awk -F'\\t' -v folder=\"$3\" '$1 == folder {{ print $2 }}' '{dir}/owners')\n\
                 printf 'drwxr-xr-x 2 %s %s 4096 Jan  1 00:00 %s\\n' \"${{uid:-0}}\" \
                 \"${{uid:-0}}\" \"$3\"\n",
                dir = stand_ins.display()
            ),
        );

        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![stand_ins];
        paths.extend(std::env::split_paths(&path));
        let mut run = command("sh");
        run.arg(self.script())
            .arg(prefix)
            .env("PATH", std::env::join_paths(paths).expect("PATH is joined"))
            .env("HOME", shell.home)
            .env_remove("XDG_DATA_HOME");
        for invoker in ["SUDO_USER", "DOAS_USER", "PKEXEC_UID"] {
            run.env_remove(invoker);
        }
        run.env("USER", user);
        if let Some(data_home) = shell.data_home {
            run.env("XDG_DATA_HOME", data_home);
        }
        if let Some((variable, value)) = shell.invoker {
            run.env(variable, value);
        }
        run.output().expect("sh runs")
    }
}

/// Every folder, file and link under `dir`, each file with its bytes and each link with where it
/// leads: what a refused run must leave as it found it.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("the folder is listed") {
            let path = entry.expect("an entry").path();
            if path.is_symlink() {
                let to = fs::read_link(&path).expect("the link is read");
                found.push((path, Some(to.into_os_string().into_encoded_bytes())));
            } else if path.is_dir() {
                found.push((path.clone(), None));
                pending.push(path);
            } else {
                let bytes = read(&path);
                found.push((path, Some(bytes)));
            }
        }
    }
    found.sort();
    found
}

/// The refusal says how to install into `/usr/local` instead, the way the script was run: `how`,
/// with `{}` for the script.
fn assert_advised(run: &Output, how: &str, script: &Path) {
    let advice = how.replace("{}", &script.display().to_string());
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains(&format!("{advice} to install into /usr/local.")),
        "not advised {advice:?}: {}",
        transcript(run)
    );
}

/// The run changed nothing and said why: exit status 1 and the refusal, which names `why`.
fn assert_refused(run: &Output, prefix: &Path, why: &str) {
    assert_eq!(run.status.code(), Some(1), "{}", transcript(run));
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        said.contains(&format!("refusing to install into {}: ", prefix.display()))
            && said.contains(why),
        "not refused for {why:?}: {}",
        transcript(run)
    );
}

/// `prefix`'s `share/crossfx/presets/Input/Clean Voice.toml`, as a user who tuned the factory
/// voice preset keeps it: under the factory name, which is all the tarball's own copy needs to
/// replace it.
fn tuned_clean_voice(prefix: &Path) -> PathBuf {
    let tuned = prefix.join("share/crossfx/presets/Input/Clean Voice.toml");
    fs::create_dir_all(tuned.parent().expect("a folder")).expect("the presets' folder is made");
    fs::write(&tuned, "the user's own tuning\n").expect("the preset is written");
    tuned
}

/// (a) `~/.local` holds the user's own presets in `share/crossfx/presets`, where the copy would
/// lay the factory presets over every one of the same name: refused, and the user's file and
/// everything else under the prefix stay as they were.
#[test]
fn install_sh_refuses_a_prefix_in_the_users_home_and_leaves_their_presets_alone() {
    let installer = Installer::new("install-home");
    let home = installer.dir("home");
    let prefix = home.join(".local");
    let mine = prefix.join("share/crossfx/presets/Input/Mine.toml");
    fs::create_dir_all(mine.parent().expect("a folder")).expect("the presets' folder is made");
    fs::write(&mine, "the user's own voice preset\n").expect("the preset is written");
    let before = snapshot(&prefix);

    let run = installer.run(&prefix, &Shell::of(&home));

    assert_refused(&run, &prefix, &format!("home, {}", home.display()));
    assert_advised(
        &run,
        "run '{}' as root, through sudo, doas or su,",
        &installer.script(),
    );
    assert_eq!(text(&mine), "the user's own voice preset\n");
    assert_eq!(snapshot(&prefix), before, "the refused prefix was changed");
}

/// (b) Under `sudo`, `$HOME` is root's: the home that counts is the invoking user's, which
/// `getent passwd "$SUDO_USER"` names — here only when asked by name, as a directory service
/// with its enumeration off answers.
#[test]
fn install_sh_under_sudo_refuses_the_home_getent_names_for_the_invoking_user() {
    let installer = Installer::new("install-sudo");
    let home = installer.dir("someone");
    let root_home = installer.dir("root");
    let prefix = home.join(".local");
    fs::create_dir_all(&prefix).expect("the prefix is made");
    let before = snapshot(&prefix);

    let shell = Shell {
        invoker: Some(("SUDO_USER", "someone")),
        unlisted: vec![account("someone", 1000, &home)],
        root: true,
        ..Shell::of(&root_home)
    };
    let run = installer.run(&prefix, &shell);

    assert_refused(
        &run,
        &prefix,
        &format!("someone's home, {}", home.display()),
    );
    assert_advised(&run, "run 'sudo {}'", &installer.script());
    assert_eq!(snapshot(&prefix), before, "the refused prefix was changed");
}

/// (c) A prefix outside the home whose `share` is the user's data home, `$XDG_DATA_HOME`.
#[test]
fn install_sh_refuses_a_prefix_whose_share_is_the_users_data_home() {
    let installer = Installer::new("install-data-home");
    let home = installer.dir("home");
    let elsewhere = installer.dir("elsewhere");
    let data_home = elsewhere.join("share");
    fs::create_dir_all(&data_home).expect("the data home is made");
    let before = snapshot(&elsewhere);

    let shell = Shell {
        data_home: Some(&data_home),
        ..Shell::of(&home)
    };
    let run = installer.run(&elsewhere, &shell);

    assert_refused(&run, &elsewhere, "a user's data home");
    assert_eq!(
        snapshot(&elsewhere),
        before,
        "the refused prefix was changed"
    );
}

/// (d) A prefix outside every home: installed under CrossFX's names, with the user unit and the
/// D-Bus activation file starting the binary where it now is. A system account whose "home"
/// holds the prefix, and a person's account whose home is `/`, are no reason to refuse it.
#[test]
fn install_sh_installs_into_a_prefix_outside_the_home_and_starts_crossfx_from_there() {
    let installer = Installer::new("install-prefix");
    let home = installer.dir("home");
    let prefix = installer.dir("prefix");

    let shell = Shell {
        listed: vec![
            account("www-data", 33, prefix.parent().expect("a parent")),
            account("odd", 1600, Path::new("/")),
        ],
        ..Shell::of(&home)
    };
    let run = installer.run(&prefix, &shell);

    assert!(run.status.success(), "{}", transcript(&run));
    assert!(prefix.join("bin/crossfx").is_file(), "no bin/crossfx");
    for presets in ["Factsoft", "BonusPresets", "Input"] {
        let dir = prefix.join("share/crossfx/presets").join(presets);
        assert!(dir.is_dir(), "no {}", dir.display());
    }
    let binary = format!("{}/bin/crossfx", prefix.display());
    let unit = text(prefix.join("lib/systemd/user/crossfx.service"));
    assert!(
        unit.lines()
            .any(|line| line.trim() == format!("ExecStart={binary} --activated")),
        "the unit does not start {binary}:\n{unit}"
    );
    let activation =
        text(prefix.join("share/dbus-1/services/io.github.blackixxce12.CrossFX.service"));
    assert!(
        activation
            .lines()
            .any(|line| line.trim() == format!("Exec={binary} --activated")),
        "the activation file does not start {binary}:\n{activation}"
    );
}

/// The list an install leaves in `share/crossfx` of what it put there.
const INSTALLED: &str = ".installed-files";

/// (e) Installing a CrossFX tarball where one was installed before is an upgrade, also where the
/// later tarball no longer ships a preset the earlier one installed: the list the earlier install
/// left says which files were its own, and the ones the later tarball dropped go, with the folders
/// they leave empty. A line of the list that leads out of `share/crossfx` is not followed, and a
/// file a user put there since is still refused.
#[test]
fn install_sh_upgrades_what_it_installed_before_and_removes_what_it_no_longer_ships() {
    let installer = Installer::new("install-again");
    let home = installer.dir("home");
    let prefix = installer.dir("prefix");
    let shell = Shell::of(&home);
    let data = prefix.join("share/crossfx");

    let first = installer.run(&prefix, &shell);
    assert!(first.status.success(), "{}", transcript(&first));
    let listed = text(data.join(INSTALLED));
    for shipped in [
        "./presets/Input/Clean Voice.toml",
        "./presets/Input/Podcast.toml",
    ] {
        assert!(
            listed.lines().any(|line| line == shipped),
            "{shipped} is not in the list:\n{listed}"
        );
    }

    // An earlier build that shipped a folder this one does not, and a list that leads outside.
    fs::create_dir_all(data.join("presets/Retired")).expect("the folder is made");
    fs::write(data.join("presets/Retired/Old.fac"), "factory\n").expect("the preset is written");
    let outside = prefix.join("share/outside.txt");
    fs::write(&outside, "someone else's\n").expect("the file is written");
    fs::write(
        data.join(INSTALLED),
        format!(
            "{listed}./presets/Retired/Old.fac\n./../outside.txt\n./presets/../../outside.txt\n"
        ),
    )
    .expect("the list is written");
    // And this build no longer ships Podcast.
    fs::remove_file(
        installer
            .unpacked
            .join("share/crossfx/presets/Input/Podcast.toml"),
    )
    .expect("Podcast is dropped from the tarball");

    let again = installer.run(&prefix, &shell);

    assert!(again.status.success(), "{}", transcript(&again));
    let input = data.join("presets/Input");
    assert!(input.join("Clean Voice.toml").is_file());
    assert!(
        !input.join("Podcast.toml").exists(),
        "a dropped preset stayed"
    );
    assert!(
        !data.join("presets/Retired").exists(),
        "a dropped folder stayed"
    );
    assert_eq!(text(&outside), "someone else's\n");
    let relisted = text(data.join(INSTALLED));
    assert!(
        relisted
            .lines()
            .any(|line| line == "./presets/Input/Clean Voice.toml")
            && !relisted.contains("Podcast")
            && !relisted.contains("Retired")
            && !relisted.contains(".."),
        "the list is not this install's:\n{relisted}"
    );

    let autosave = data.join("presets/AutoSave/Rock.fac");
    fs::create_dir_all(autosave.parent().expect("a folder")).expect("the folder is made");
    fs::write(&autosave, "the user's own\n").expect("the edit is written");
    let before = snapshot(&prefix);
    let refused = installer.run(&prefix, &shell);
    assert_refused(
        &refused,
        &prefix,
        "already holds presets/AutoSave, which neither this CrossFX ships nor an earlier one \
         installed there",
    );
    assert_eq!(snapshot(&prefix), before, "the refused prefix was changed");
}

/// (f) Run as root with nobody to go by — `su`, `su -`, a root login: `$HOME` is root's and no
/// variable names the user. A prefix in anyone else's home is still refused, the home of every
/// account the password database lists from `UID_MIN` on, and the voice preset the user tuned
/// under its factory name stays theirs.
#[test]
fn install_sh_run_as_root_refuses_the_home_of_any_account_it_lists() {
    let installer = Installer::new("install-root");
    let root_home = installer.dir("root");
    let alice = installer.dir("alice");
    let prefix = alice.join(".local");
    let tuned = tuned_clean_voice(&prefix);
    let before = snapshot(&prefix);

    let shell = Shell {
        listed: vec![account("alice", 1500, &alice)],
        root: true,
        ..Shell::of(&root_home)
    };
    let run = installer.run(&prefix, &shell);

    assert_refused(&run, &prefix, &format!("alice's home, {}", alice.display()));
    assert_advised(&run, "run '{}'", &installer.script());
    assert_eq!(text(&tuned), "the user's own tuning\n");
    assert_eq!(snapshot(&prefix), before, "the refused prefix was changed");
}

/// (g) Under `doas` and `pkexec`, as under `sudo`, the invoking user's home is refused: `doas`
/// names the user in `DOAS_USER`, `pkexec` gives the uid in `PKEXEC_UID`.
#[test]
fn install_sh_under_doas_or_pkexec_refuses_the_invoking_users_home() {
    let installer = Installer::new("install-doas");
    let root_home = installer.dir("root");
    let home = installer.dir("someone");
    let prefix = home.join(".local");
    let tuned = tuned_clean_voice(&prefix);
    let before = snapshot(&prefix);

    for invoker in [("DOAS_USER", "someone"), ("PKEXEC_UID", "1000")] {
        let shell = Shell {
            invoker: Some(invoker),
            unlisted: vec![account("someone", 1000, &home)],
            root: true,
            ..Shell::of(&root_home)
        };
        let run = installer.run(&prefix, &shell);

        assert_refused(
            &run,
            &prefix,
            &format!("someone's home, {}", home.display()),
        );
        let how = match invoker.0 {
            "DOAS_USER" => "run 'doas {}'",
            _ => "run 'pkexec {}'",
        };
        assert_advised(&run, how, &installer.script());
        assert_eq!(text(&tuned), "the user's own tuning\n", "{invoker:?}");
        assert_eq!(snapshot(&prefix), before, "{invoker:?} changed the prefix");
    }
}

/// (h) An administrator's `sudo` for another account: `SUDO_USER` names the administrator, and
/// the prefix is in the other account's home, which is refused as well.
#[test]
fn install_sh_under_sudo_refuses_another_accounts_home_as_well() {
    let installer = Installer::new("install-sudo-other");
    let root_home = installer.dir("root");
    let admin = installer.dir("admin");
    let alice = installer.dir("alice");
    let prefix = alice.join(".local");
    let tuned = tuned_clean_voice(&prefix);
    let before = snapshot(&prefix);

    let shell = Shell {
        invoker: Some(("SUDO_USER", "admin")),
        listed: vec![
            account("admin", 1001, &admin),
            account("alice", 1500, &alice),
        ],
        root: true,
        ..Shell::of(&root_home)
    };
    let run = installer.run(&prefix, &shell);

    assert_refused(&run, &prefix, &format!("alice's home, {}", alice.display()));
    assert_eq!(text(&tuned), "the user's own tuning\n");
    assert_eq!(snapshot(&prefix), before, "the refused prefix was changed");
}

/// (i) Wherever the prefix lies, a `share/crossfx` that holds what the tarball does not ship —
/// unsaved edits in `AutoSave/`, the `.bak` of a preset saved over, the fonts a user added — or
/// that is a link, or holds one, is someone's presets: refused, and left as it was.
#[test]
fn install_sh_refuses_a_prefix_whose_share_crossfx_holds_what_the_tarball_does_not_ship() {
    let installer = Installer::new("install-stray");
    let home = installer.dir("home");
    for (tag, stray, first) in [
        ("autosave", "presets/AutoSave/Rock.fac", "presets/AutoSave"),
        (
            "backup",
            "presets/Input/Clean Voice.toml.bak",
            "presets/Input/Clean Voice.toml.bak",
        ),
        ("fonts", "fonts/Gilroy-Regular.ttf", "fonts"),
    ] {
        let prefix = installer.dir(&format!("opt-{tag}"));
        let file = prefix.join("share/crossfx").join(stray);
        fs::create_dir_all(file.parent().expect("a folder")).expect("the folder is made");
        fs::write(&file, "the user's own\n").expect("the file is written");
        let before = snapshot(&prefix);

        let run = installer.run(&prefix, &Shell::of(&home));

        assert_refused(&run, &prefix, &format!("already holds {first}, "));
        assert_eq!(
            snapshot(&prefix),
            before,
            "{tag}: the refused prefix was changed"
        );
    }

    let data = installer.dir("someones-data");
    tuned_clean_voice(&data);
    let prefix = installer.dir("opt-link");
    fs::create_dir_all(prefix.join("share")).expect("share/ is made");
    symlink(data.join("share/crossfx"), prefix.join("share/crossfx")).expect("the link is made");
    let before = (snapshot(&prefix), snapshot(&data));

    let run = installer.run(&prefix, &Shell::of(&home));

    assert_refused(&run, &prefix, "is not a folder of its own");
    assert_eq!(
        (snapshot(&prefix), snapshot(&data)),
        before,
        "the link or what it leads to was changed"
    );

    // A presets folder that is a link is refused as the link it is.
    let prefix = installer.dir("opt-presets-link");
    fs::create_dir_all(prefix.join("share/crossfx")).expect("share/crossfx is made");
    symlink(
        data.join("share/crossfx/presets"),
        prefix.join("share/crossfx/presets"),
    )
    .expect("the link is made");
    let before = (snapshot(&prefix), snapshot(&data));

    let run = installer.run(&prefix, &Shell::of(&home));

    assert_refused(
        &run,
        &prefix,
        &format!(
            "{} is a link, and the copy would follow it",
            prefix.join("share/crossfx/presets").display()
        ),
    );
    assert_eq!(
        (snapshot(&prefix), snapshot(&data)),
        before,
        "the link or what it leads to was changed"
    );
}

/// (j) A prefix outside every home whose `share` is a link into one — here into the data home of
/// a user who tuned a factory voice preset, and kept nothing else there that the tarball does not
/// ship: the copy would follow the link and replace that preset, so the prefix is refused for the
/// home its presets would land in, and the link and the user's folder stay as they were.
#[test]
fn install_sh_refuses_a_prefix_whose_share_leads_into_a_home() {
    let installer = Installer::new("install-share-link");
    let root_home = installer.dir("root");
    let alice = installer.dir("alice");
    let tuned = tuned_clean_voice(&alice.join(".local"));
    let prefix = installer.dir("opt-share-link");
    symlink(alice.join(".local/share"), prefix.join("share")).expect("the link is made");
    let before = (snapshot(&prefix), snapshot(&alice));

    let shell = Shell {
        listed: vec![account("alice", 1500, &alice)],
        root: true,
        ..Shell::of(&root_home)
    };
    let run = installer.run(&prefix, &shell);

    assert_refused(
        &run,
        &prefix,
        &format!(
            "its share/crossfx leads to {}, inside alice's home",
            alice.join(".local/share/crossfx").display()
        ),
    );
    assert_eq!(text(&tuned), "the user's own tuning\n");
    assert_eq!(
        (snapshot(&prefix), snapshot(&alice)),
        before,
        "the link or the home it leads into was changed"
    );
}

/// (k) Run as root with nobody to go by, a home the password database does not list — a
/// directory service's with its enumeration off, outside `/home` — is still kept clear: it belongs
/// to its account, one of the people's. A prefix in it is refused, and so is one of its folders
/// that does not exist yet, and the voice preset the user tuned under its factory name stays
/// theirs. A folder of root's or of a system account's is no reason to refuse.
#[test]
fn install_sh_run_as_root_refuses_a_folder_that_belongs_to_a_persons_account() {
    let installer = Installer::new("install-owned");
    let root_home = installer.dir("root");
    let bob = installer.dir("srv/bob");
    if ["/home", "/root"].iter().any(|top| bob.starts_with(top)) {
        // Root's install refuses all of /home and /root before it asks who owns a folder.
        eprintln!(
            "skipped: the temporary directory, {}, is under /home or /root",
            bob.display()
        );
        return;
    }
    let tuned = tuned_clean_voice(&bob.join(".local"));
    let before = snapshot(&bob);
    let shell = Shell {
        unlisted: vec![account("bob", 1500, &bob)],
        root: true,
        owners: vec![(bob.as_path(), 1500)],
        ..Shell::of(&root_home)
    };

    for prefix in [bob.join(".local"), bob.join("not/made/yet")] {
        let run = installer.run(&prefix, &shell);

        assert_refused(
            &run,
            &prefix,
            &format!(
                "it is in {}, which belongs to bob, one of the accounts the system gives people",
                bob.display()
            ),
        );
        assert_advised(&run, "run '{}'", &installer.script());
    }
    assert_eq!(text(&tuned), "the user's own tuning\n");
    assert_eq!(snapshot(&bob), before, "bob's folder was changed");

    let opt = installer.dir("opt");
    let shell = Shell {
        listed: vec![account("www-data", 33, &opt)],
        root: true,
        owners: vec![(opt.as_path(), 33)],
        ..Shell::of(&root_home)
    };
    let run = installer.run(&opt.join("crossfx"), &shell);

    assert!(run.status.success(), "{}", transcript(&run));
    assert!(opt.join("crossfx/bin/crossfx").is_file(), "no bin/crossfx");
}

/// (l) A directory service gives people uids far above `UID_MAX`, 60000 by default — SSSD's
/// mapping of Active Directory from 200000 on, a FreeIPA domain's range of 200000 ids anywhere up
/// to two billion — and systemd-homed from 60001. Run as root with nobody to go by, such an
/// account's home is kept clear all the same, whether the password database lists it or only
/// answers for its uid and the folder belongs to it, and the voice preset the user tuned under its
/// factory name stays theirs. The two overflow ids up there, 65534 and 4294967294 — `nobody`,
/// `nfsnobody`, an owner the kernel or NFS cannot map — are nobody's: a home or a folder of
/// theirs is no reason to refuse.
#[test]
fn install_sh_run_as_root_keeps_clear_the_homes_of_uids_above_uid_max_but_not_nobodys() {
    let installer = Installer::new("install-high-uid");
    let root_home = installer.dir("root");
    let carol = installer.dir("ipa/carol");
    let prefix = carol.join(".local");
    let tuned = tuned_clean_voice(&prefix);
    let before = snapshot(&carol);

    for uid in [60_001, 200_500, 1_668_600_005] {
        let shell = Shell {
            listed: vec![account("carol", uid, &carol)],
            root: true,
            ..Shell::of(&root_home)
        };
        let run = installer.run(&prefix, &shell);

        assert_refused(&run, &prefix, &format!("carol's home, {}", carol.display()));
        assert_eq!(text(&tuned), "the user's own tuning\n", "uid {uid}");
        assert_eq!(
            snapshot(&carol),
            before,
            "uid {uid}: carol's folder was changed"
        );
    }

    if ["/home", "/root"].iter().any(|top| carol.starts_with(top)) {
        // Root's install refuses all of /home and /root before it asks who owns a folder.
        eprintln!(
            "the owners' part skipped: the temporary directory, {}, is under /home or /root",
            carol.display()
        );
        return;
    }
    let shell = Shell {
        unlisted: vec![account("carol", 1_668_600_005, &carol)],
        root: true,
        owners: vec![(carol.as_path(), 1_668_600_005)],
        ..Shell::of(&root_home)
    };
    let run = installer.run(&prefix, &shell);

    assert_refused(
        &run,
        &prefix,
        &format!(
            "it is in {}, which belongs to carol, one of the accounts the system gives people",
            carol.display()
        ),
    );
    assert_eq!(text(&tuned), "the user's own tuning\n");
    assert_eq!(snapshot(&carol), before, "carol's folder was changed");

    for (name, uid) in [("nobody", 65_534), ("nfsnobody", 4_294_967_294)] {
        let shared = installer.dir(&format!("shared-{name}"));
        let shell = Shell {
            listed: vec![account(name, uid, &shared)],
            root: true,
            owners: vec![(shared.as_path(), uid)],
            ..Shell::of(&root_home)
        };
        let run = installer.run(&shared.join("crossfx"), &shell);

        assert!(run.status.success(), "{name}: {}", transcript(&run));
        assert!(
            shared.join("crossfx/bin/crossfx").is_file(),
            "{name}: no bin/crossfx"
        );
    }
}
