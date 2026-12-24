//! The build of `crossfx-driver-setup.exe` (driver design rev 2 §3.2.1, rev 3 §3.2 items 4 and 7):
//!
//! * the package's compiled-in hashes, generated from `packaging/windows/fxvad/manifest.toml`, the
//!   one source of truth for the driver's bytes: the INF by its **placed** CRLF bytes
//!   (`placed_sha256`, `placed_size`; D27), the `.sys` and the catalog by `sha256` and `size` (pinned
//!   since the first pin, OA2; an empty hash — a bump in review — refuses the file, exit 12);
//! * the version information (product "CrossFX", never FxSound LLC's name) and the `asInvoker`
//!   manifest (`assets/windows/crossfx-driver-setup.exe.manifest`);
//! * the DLL search as a build invariant: `/DEPENDENTLOADFLAG:0x800` (`LOAD_LIBRARY_SEARCH_SYSTEM32`
//!   for the static imports), and `/DELAYLOAD` for the DLLs that are not KnownDLLs, with
//!   `delayimp.lib`, so that nothing of theirs loads before `main`'s first call,
//!   `SetDefaultDllDirectories` (the hardening crate's `dll`; T-B6 checks the PE in W4).
//!
//! What decides is the target (`CARGO_CFG_TARGET_OS`), as in crossfx-app's build script: a Linux
//! build gets nothing of this.

use std::fmt::Write as _;
use std::path::PathBuf;

/// The DLLs delay-loaded, as `crossfx_hardening::dll::DELAY_LOADED` lists them (a test holds the
/// two equal: a build script cannot link the hardening crate).
const DELAY_LOADED: [&str; 5] = [
    "newdev.dll",
    "msi.dll",
    "cfgmgr32.dll",
    "wtsapi32.dll",
    "propsys.dll",
];

/// `crossfx_hardening::dll::DEPENDENT_LOAD_FLAG`.
const DEPENDENT_LOAD_FLAG: u32 = 0x800;

/// The CI-only features (`src/ci.rs`; driver design rev 2 §6.3), as cargo names them to a build
/// script.
const CI_ONLY_FEATURES: [(&str, &str); 3] = [
    ("CARGO_FEATURE_CI_FAULTS", "ci-faults"),
    ("CARGO_FEATURE_CI_SERVER_ACCEPT", "ci-server-accept"),
    ("CARGO_FEATURE_CI_FOREIGN_DEVNODE", "ci-foreign-devnode"),
];

/// The release workflow sets `CROSSFX_RELEASE_BUILD=1` on every job: no CI-only feature (and so
/// no foreign-devnode tool, which needs one) may be built there, as `crossfx-app`'s build script
/// refuses its `crash-test` feature (T-B10).
fn refuse_ci_only_in_a_release() {
    println!("cargo::rerun-if-env-changed=CROSSFX_RELEASE_BUILD");
    let release = std::env::var("CROSSFX_RELEASE_BUILD").is_ok_and(|value| value.trim() == "1");
    let on: Vec<&str> = CI_ONLY_FEATURES
        .iter()
        .filter(|(variable, _)| std::env::var_os(variable).is_some())
        .map(|(_, name)| *name)
        .collect();
    assert!(
        !(release && !on.is_empty()),
        "the cargo features {} make the driver helper's CI-only build (the driver design rev 2 \
         section 6.3), which is never released: refused under CROSSFX_RELEASE_BUILD=1",
        on.join(", ")
    );
}

fn main() {
    refuse_ci_only_in_a_release();
    let root = repo_root();
    let manifest = root
        .join("packaging")
        .join("windows")
        .join("fxvad")
        .join("manifest.toml");
    println!("cargo::rerun-if-changed=build.rs");
    let history = manifest.with_file_name("pin-history.toml");
    println!("cargo::rerun-if-changed={}", manifest.display());
    println!("cargo::rerun-if-changed={}", history.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", manifest.display()));
    let history_text = std::fs::read_to_string(&history)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", history.display()));
    let mut generated = generate(&text);
    generated.push_str(&generate_history(&history_text));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    std::fs::write(out.join("package.rs"), generated).expect("write package.rs");

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:{DEPENDENT_LOAD_FLAG:#x}");
        for dll in DELAY_LOADED {
            println!("cargo::rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
    }
    resources::embed(&root);
}

/// The repository root: `crates/crossfx-driver-setup` is two levels below it.
fn repo_root() -> PathBuf {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    dir.ancestors()
        .nth(2)
        .expect("crates/crossfx-driver-setup is two levels below the root")
        .to_path_buf()
}

/// One `[[file]]` table of the manifest, as far as the helper needs it.
#[derive(Default)]
struct Entry {
    role: String,
    arch: String,
    from: String,
    install_as: String,
    size: String,
    sha256: String,
    placed_size: String,
    placed_sha256: String,
}

/// A value of the manifest's subset grammar (its header): a basic string without escapes, a
/// literal string, a number or a boolean, with an optional comment after it.
fn value_of(raw: &str) -> String {
    let raw = raw.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = raw.strip_prefix(quote) {
            return rest.split(quote).next().unwrap_or("").to_owned();
        }
    }
    raw.split('#').next().unwrap_or("").trim().to_owned()
}

/// The Rust source of the compiled-in package.
fn generate(manifest: &str) -> String {
    let mut entries: Vec<Entry> = Vec::new();
    let mut bundle = String::new();
    let mut driver_ver = String::new();
    let mut in_file = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[file]]" {
            entries.push(Entry::default());
            in_file = true;
            continue;
        }
        if line.starts_with('[') {
            in_file = false;
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value_of(raw));
        if !in_file {
            if key == "bundle" {
                bundle = value;
            }
            continue;
        }
        let entry = entries.last_mut().expect("inside a [[file]] table");
        match key {
            "role" => entry.role = value,
            "arch" => entry.arch = value,
            "from" => entry.from = value,
            "install_as" => entry.install_as = value,
            "size" => entry.size = value,
            "sha256" => entry.sha256 = value.to_ascii_lowercase(),
            "placed_size" => entry.placed_size = value,
            "placed_sha256" => entry.placed_sha256 = value.to_ascii_lowercase(),
            "driver_ver" => driver_ver = value,
            _ => {}
        }
    }
    let mut out = String::from(
        "// Generated by build.rs from packaging/windows/fxvad/manifest.toml. Do not edit.\n\n",
    );
    let _ = writeln!(
        out,
        "/// The manifest's `bundle`.\npub const MANIFEST_BUNDLE: bool = {};",
        bundle == "true"
    );
    let _ = writeln!(
        out,
        "/// The INF's `DriverVer`, as the manifest pins it.\npub const MANIFEST_DRIVER_VER: &str = {driver_ver:?};"
    );
    let _ = writeln!(
        out,
        "/// The DLLs the build delay-loads.\npub const LINKED_DELAY_LOADED: [&str; {}] = {DELAY_LOADED:?};",
        DELAY_LOADED.len()
    );
    let _ = writeln!(
        out,
        "/// The `/DEPENDENTLOADFLAG` the build links with.\npub const LINKED_DEPENDENT_LOAD_FLAG: u32 = {DEPENDENT_LOAD_FLAG:#x};"
    );
    out.push_str("/// The package's files: the placed INF, the `.sys` and the catalog.\n");
    out.push_str("pub const PACKAGE_FILES: &[PackageFile] = &[\n");
    for entry in entries.iter().filter(|e| e.from == "package") {
        let (sha256, size) = if entry.role == "inf" {
            (&entry.placed_sha256, &entry.placed_size)
        } else {
            (&entry.sha256, &entry.size)
        };
        let size: u64 = size.parse().unwrap_or(0);
        let _ = writeln!(
            out,
            "    PackageFile {{ role: {:?}, arch: {:?}, install_as: {:?}, sha256: {:?}, size: {size} }},",
            entry.role, entry.arch, entry.install_as, sha256
        );
    }
    out.push_str("];\n");
    out
}

/// The Rust source of the earlier pins, from `pin-history.toml` (`[[pin]]` tables of the
/// manifest's subset grammar): every INF/catalog pair an earlier CrossFX bundled (R3, pc8).
fn generate_history(history: &str) -> String {
    #[derive(Default)]
    struct Pin {
        arch: String,
        version: String,
        inf_sha256: String,
        cat_sha256: String,
    }
    let mut pins: Vec<Pin> = Vec::new();
    let mut in_pin = false;
    for line in history.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[pin]]" {
            pins.push(Pin::default());
            in_pin = true;
            continue;
        }
        if line.starts_with('[') {
            in_pin = false;
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        if !in_pin {
            continue;
        }
        let pin = pins.last_mut().expect("inside a [[pin]] table");
        let value = value_of(raw);
        match key.trim() {
            "arch" => pin.arch = value,
            "version" => pin.version = value,
            "inf_sha256" => pin.inf_sha256 = value.to_ascii_lowercase(),
            "cat_sha256" => pin.cat_sha256 = value.to_ascii_lowercase(),
            _ => {}
        }
    }
    let mut out = String::from(
        "/// The pins earlier CrossFX releases bundled (pin-history.toml), for R3's identity check.\n\
         pub const EARLIER_PINS: &[EarlierPin] = &[\n",
    );
    for pin in &pins {
        let _ = writeln!(
            out,
            "    EarlierPin {{ arch: {:?}, version: {:?}, inf_sha256: {:?}, cat_sha256: {:?} }},",
            pin.arch, pin.version, pin.inf_sha256, pin.cat_sha256
        );
    }
    out.push_str("];\n");
    out
}

#[cfg(windows)]
mod resources {
    use std::path::Path;

    /// The binary these resources are for; here, not at the top: only a Windows host compiles them,
    /// and on any other host a constant up there would be dead code (`-D warnings` in CI).
    const BINARY: &str = "crossfx-driver-setup";
    const COMPANY: &str = "CrossFX contributors";
    /// The product: never "FxSound", FxSound LLC's product.
    const PRODUCT: &str = "CrossFX";
    const DESCRIPTION: &str = "CrossFX driver setup";
    const COPYRIGHT: &str = "Copyright \u{a9} CrossFX contributors. Free software under the GNU \
        Affero General Public License, version 3 or later; it comes with ABSOLUTELY NO WARRANTY.";
    const LANGUAGE: u16 = 0x0409;

    pub fn embed(root: &Path) {
        let manifest = root
            .join("assets")
            .join("windows")
            .join("crossfx-driver-setup.exe.manifest");
        println!("cargo::rerun-if-changed={}", manifest.display());
        let manifest = manifest
            .to_str()
            .unwrap_or_else(|| panic!("{} is not valid Unicode", manifest.display()))
            .to_owned();
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_language(LANGUAGE)
            .set("CompanyName", COMPANY)
            .set("ProductName", PRODUCT)
            .set("FileDescription", DESCRIPTION)
            .set("InternalName", BINARY)
            .set("OriginalFilename", &format!("{}.exe", BINARY))
            .set("LegalCopyright", COPYRIGHT)
            .set_manifest_file(&manifest);
        if let Err(err) = resource.compile_for(BINARY) {
            panic!(
                "could not compile the Windows resources of {}.exe: {err}",
                BINARY
            );
        }
    }
}

#[cfg(not(windows))]
mod resources {
    pub fn embed(_root: &std::path::Path) {
        println!(
            "cargo::warning=crossfx-driver-setup.exe is built without its version information \
             and manifest: they are compiled by winresource, which is only built on a Windows host"
        );
    }
}
