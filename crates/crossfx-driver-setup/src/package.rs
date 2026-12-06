//! The package's compiled-in hashes and the check of the files beside the helper (driver design
//! rev 2 §3.2.1, rev 3 §2.3, D27; T-U3). The hashes come from `manifest.toml` at build time
//! (`build.rs`): the INF by its placed CRLF bytes, the `.sys` and the catalog by their bytes. An
//! empty hash — as the binaries had before the first pin (OA2), or a bump in review — refuses the
//! file: the helper never installs a byte the manifest does not pin.
//!
//! Only `install` reads the package files (rows 7, 8 and 11, exit 12). `remove`, `forget` and
//! `rollback` never do: they work from the record, the tag and the published INF name, and they
//! compare a published INF with these constants only (rev 2 §3.2.5 R3).

use std::path::{Path, PathBuf};

use crate::os::{Os, OsError};

/// One file of the package as the manifest pins it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageFile {
    /// `inf`, `sys` or `cat`.
    pub role: &'static str,
    /// `x64`.
    pub arch: &'static str,
    /// Its place under the install folder, `drivers/fxvad/x64/fxvad.inf`.
    pub install_as: &'static str,
    /// Its SHA-256, lower-case hex: the placed form for the INF; empty when not pinned yet.
    pub sha256: &'static str,
    /// Its size in bytes: the placed size for the INF.
    pub size: u64,
}

/// A driver package an earlier CrossFX release bundled (`pin-history.toml`): what R3 accepts for a
/// package entry that release added, after a pin bump (pc8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierPin {
    /// `x64`.
    pub arch: &'static str,
    /// The driver's version, `14.1.0.0`.
    pub version: &'static str,
    /// The placed INF's SHA-256.
    pub inf_sha256: &'static str,
    /// The catalog's SHA-256.
    pub cat_sha256: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/package.rs"));

/// The pins the helper holds the package to: [`PACKAGE_FILES`] and [`EARLIER_PINS`], compiled in
/// from the manifest and `pin-history.toml`; the tests give their own, so that the transaction is
/// tested with a package of made-up bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pins(pub &'static [PackageFile], pub &'static [EarlierPin]);

impl Default for Pins {
    fn default() -> Self {
        Self(PACKAGE_FILES, EARLIER_PINS)
    }
}

impl Pins {
    /// The package file of `role` for `arch`.
    #[must_use]
    pub fn file(&self, role: &str, arch: &str) -> Option<&'static PackageFile> {
        self.0
            .iter()
            .find(|f| f.role == role && f.arch.eq_ignore_ascii_case(arch))
    }

    /// The SHA-256 of the placed INF for `arch`: what a published `oemNN.inf` CrossFX added must
    /// equal (`SetupCopyOEMInf` keeps the bytes).
    #[must_use]
    pub fn inf_sha256(&self, arch: &str) -> Option<&'static str> {
        self.file("inf", arch)
            .map(|f| f.sha256)
            .filter(|hash| is_hash(hash))
    }

    /// The SHA-256 of the catalog for `arch`.
    #[must_use]
    pub fn cat_sha256(&self, arch: &str) -> Option<&'static str> {
        self.file("cat", arch)
            .map(|f| f.sha256)
            .filter(|hash| is_hash(hash))
    }

    /// R3's identity check of a package CrossFX added (rev 2 §3.2.5): the entry's recorded INF hash,
    /// the published INF's bytes and the catalog in its store folder are one pinned pair for `arch`
    /// — this build's, or one an earlier CrossFX bundled ([`EarlierPin`]), so that a package an
    /// older release added is still recognised after a pin bump.
    #[must_use]
    pub fn accepts_added(
        &self,
        arch: &str,
        recorded_inf: &str,
        published_inf: &str,
        catalog: &str,
    ) -> bool {
        let same = |a: &str, b: &str| is_hash(b) && a.eq_ignore_ascii_case(b);
        let pair = |inf: &str, cat: &str| {
            same(recorded_inf, inf) && same(published_inf, inf) && same(catalog, cat)
        };
        let current = matches!(
            (self.inf_sha256(arch), self.cat_sha256(arch)),
            (Some(inf), Some(cat)) if pair(inf, cat)
        );
        current
            || self
                .1
                .iter()
                .filter(|p| p.arch.eq_ignore_ascii_case(arch))
                .any(|p| pair(p.inf_sha256, p.cat_sha256))
    }
}

/// 64 lower-case hex digits.
pub fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The package beside the helper, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPackage {
    /// The INF to stage and to install from.
    pub inf: PathBuf,
}

/// Why a package file was refused (exit 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageProblem {
    /// The manifest pins no hash for it (a pin not yet reviewed, OA2).
    NotPinned(&'static str),
    /// It is not there.
    Missing(PathBuf),
    /// Its bytes differ from the pin.
    Differs(PathBuf),
    /// It could not be read.
    Unreadable(PathBuf, OsError),
    /// The build carries no package for this architecture.
    NoPackage,
}

impl std::fmt::Display for PackageProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPinned(file) => write!(f, "{file}: no hash pinned in this build"),
            Self::Missing(path) => write!(f, "{} is missing", path.display()),
            Self::Differs(path) => write!(f, "{} differs from the pinned bytes", path.display()),
            Self::Unreadable(path, error) => write!(f, "{}: {error}", path.display()),
            Self::NoPackage => f.write_str("this build carries no driver package"),
        }
    }
}

/// Check every package file for `arch` beside the image folder `app_dir` against the compiled-in
/// hashes: all present and equal, or the problems (exit 12).
///
/// # Errors
/// Every problem found.
pub fn check(
    os: &mut impl Os,
    app_dir: &Path,
    arch: &str,
    pins: Pins,
) -> Result<CheckedPackage, Vec<PackageProblem>> {
    let files: Vec<&PackageFile> = pins
        .0
        .iter()
        .filter(|f| f.arch.eq_ignore_ascii_case(arch))
        .collect();
    if files.is_empty() || !files.iter().any(|f| f.role == "inf") {
        return Err(vec![PackageProblem::NoPackage]);
    }
    let mut problems = Vec::new();
    let mut inf = None;
    for file in files {
        let path = app_dir.join(file.install_as.replace('/', "\\"));
        if file.role == "inf" {
            inf = Some(path.clone());
        }
        if !is_hash(file.sha256) {
            problems.push(PackageProblem::NotPinned(file.install_as));
            continue;
        }
        match os.file_sha256(&path) {
            Ok(Some(hash)) if hash.eq_ignore_ascii_case(file.sha256) => {}
            Ok(Some(_)) => problems.push(PackageProblem::Differs(path)),
            Ok(None) => problems.push(PackageProblem::Missing(path)),
            Err(error) => problems.push(PackageProblem::Unreadable(path, error)),
        }
    }
    match (problems.is_empty(), inf) {
        (true, Some(inf)) => Ok(CheckedPackage { inf }),
        _ => Err(problems),
    }
}
