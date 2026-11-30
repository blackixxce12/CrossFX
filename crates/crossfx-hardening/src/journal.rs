//! The journal rules of the elevated helpers (driver design rev 3 §3.2 item 7 (c), rev 2 §3.2.1
//! and §3.3; the APO design §4.2).
//!
//! A helper changes the system in steps that cannot be made atomic (a package staged, a devnode
//! created, registered, tagged, installed), and the release build aborts on a panic (the
//! workspace's `panic = "abort"`), so an aborted run leaves the system between two steps. The
//! journal is what lets the next run finish or undo it. Its rules, the same for both helpers:
//!
//! 1. **Write-ahead.** Before a step changes anything, the journal records what the step is about
//!    to do (the intent: `State = Installing`, `DeviceInstanceId` before the devnode is
//!    registered…), flushes it to disk and reads it back; only then does the step run
//!    ([`WriteAhead::step`]). A step whose intent cannot be recorded does not run.
//! 2. **Idempotent steps.** Every step is written so that running it again after an abort at any
//!    point is harmless, and a step already recorded as done is skipped
//!    ([`WriteAhead::done`]): a recovery run walks the same steps.
//! 3. **A protected key, read back.** The journal lives under `HKLM` in a key the helper creates
//!    with an explicit protected DACL ([`KeyAccess`]: SYSTEM and Administrators full control, and
//!    for the driver's record Users read), resets when an existing key's DACL differs, and reads
//!    back after setting ([`dacl_matches`]); a key whose DACL still differs is not written to.
//! 4. **The version is never lowered** ([`version_to_write`]): an older setup run over a newer
//!    one's record keeps the newer `RecordVersion`, so that the newer CrossFX still reads it.
//! 5. **Bounded run time** (`deadline`) and **the compiled-in actionable set** (`eligible`): the
//!    journal's key and value names are constants of crossfx-core (`fxvad::RECORD_KEY`,
//!    `fxvad::value`), never taken from a caller.
//!
//! The record's formats are crossfx-core's (`fxvad::RegValue`, `fxvad::value`,
//! `fxvad::RECORD_VERSION`): this module only stores what the helper composes with them. The two
//! helpers keep separate journals: the driver's `HKLM\SOFTWARE\CrossFX\Fxvad`, the APO's
//! `HKLM\SOFTWARE\CrossFX\Engine` (1.2.0).

use std::collections::BTreeSet;
use std::fmt;

use crossfx_core::fxvad::RegValue;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_SUCCESS, HLOCAL,
    LocalFree, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_SET_VALUE, KEY_WOW64_64KEY,
    REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_DWORD, REG_MULTI_SZ,
    REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyExW, RegDeleteValueW, RegFlushKey, RegGetKeySecurity, RegQueryValueExW,
    RegSetKeySecurity, RegSetValueExW,
};
use windows_core::{PCWSTR, PWSTR};

use crate::wide;

// ---- the key's DACL -------------------------------------------------------------------------

/// Who may do what with a journal's key: always protected (nothing inherited), SYSTEM and
/// Administrators full control, and Users read where the app must read it unelevated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyAccess {
    /// Whether Users (`BU`) may read it.
    pub users_read: bool,
}

/// The driver's record `HKLM\SOFTWARE\CrossFX\Fxvad`: the app and `--self-test` read it
/// unelevated (rev 2 §3.3).
pub const RECORD_ACCESS: KeyAccess = KeyAccess { users_read: true };

/// An admin-only journal (the APO's `…\Engine`, 1.2.0).
pub const ADMIN_ONLY: KeyAccess = KeyAccess { users_read: false };

/// `KEY_ALL_ACCESS`.
const KEY_ALL: u32 = 0x000F_003F;
/// `KEY_READ` (`KEY_EXECUTE` is the same value).
const KEY_READ_MASK: u32 = 0x0002_0019;
/// `CONTAINER_INHERIT_ACE`'s SDDL flag: subkeys get the same ACEs.
const CI: &str = "CI";

impl KeyAccess {
    /// The DACL as SDDL.
    #[must_use]
    pub const fn sddl(self) -> &'static str {
        if self.users_read {
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)"
        } else {
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)"
        }
    }

    /// The ACEs it means, in the comparable form.
    fn aces(self) -> BTreeSet<Ace> {
        let mut aces =
            BTreeSet::from([Ace::allow(CI, KEY_ALL, "SY"), Ace::allow(CI, KEY_ALL, "BA")]);
        if self.users_read {
            aces.insert(Ace::allow(CI, KEY_READ_MASK, "BU"));
        }
        aces
    }
}

/// One ACE, comparable: its type, its flags (sorted), its rights as a mask, its trustee as the
/// SDDL alias where it has one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Ace {
    kind: String,
    flags: Vec<String>,
    rights: u32,
    trustee: String,
}

impl Ace {
    fn allow(flags: &str, rights: u32, trustee: &str) -> Self {
        Self {
            kind: "A".into(),
            flags: split_pairs(flags),
            rights,
            trustee: trustee.into(),
        }
    }
}

/// SDDL's two-letter tokens (`CIOI` → `CI`, `OI`), sorted.
fn split_pairs(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut pairs: Vec<String> = chars.chunks(2).map(|pair| pair.iter().collect()).collect();
    pairs.sort();
    pairs
}

/// An ACE's rights field as a mask: the key aliases, the generic ones, or a hex number.
fn rights_mask(text: &str) -> Option<u32> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }
    let mut mask = 0;
    for pair in split_pairs(text) {
        mask |= match pair.as_str() {
            "KA" => KEY_ALL,
            "KR" | "KX" => KEY_READ_MASK,
            "KW" => 0x0002_0006,
            "GA" => 0x1000_0000,
            "GR" => 0x8000_0000,
            "GW" => 0x4000_0000,
            "GX" => 0x2000_0000,
            "RC" => 0x0002_0000,
            "SD" => 0x0001_0000,
            "WD" => 0x0004_0000,
            "WO" => 0x0008_0000,
            _ => return None,
        };
    }
    Some(mask)
}

/// A trustee as its SDDL alias where the three that matter have one.
fn trustee(text: &str) -> String {
    match text {
        "S-1-5-18" => "SY".into(),
        "S-1-5-32-544" => "BA".into(),
        "S-1-5-32-545" => "BU".into(),
        other => other.into(),
    }
}

/// How a read DACL differs from the one wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaclMismatch {
    /// Not protected: it inherits from its parent.
    NotProtected,
    /// Not SDDL of a DACL this check reads.
    Unreadable(String),
    /// Other ACEs: those missing and those extra.
    Aces {
        /// Wanted and not there.
        missing: Vec<String>,
        /// There and not wanted.
        extra: Vec<String>,
    },
}

impl fmt::Display for DaclMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotProtected => f.write_str("the DACL is not protected"),
            Self::Unreadable(sddl) => write!(f, "the DACL cannot be read: {sddl}"),
            Self::Aces { missing, extra } => {
                write!(f, "the DACL differs: missing {missing:?}, extra {extra:?}")
            }
        }
    }
}

/// The ACEs of `sddl`'s DACL, and whether it is protected.
fn parse_dacl(sddl: &str) -> Result<(bool, BTreeSet<Ace>), DaclMismatch> {
    let unreadable = || DaclMismatch::Unreadable(sddl.to_owned());
    let start = sddl.find("D:").ok_or_else(unreadable)?;
    let dacl = &sddl[start + 2..];
    // The DACL ends where another part (`S:` for a SACL) begins outside the parentheses.
    let open = dacl.find('(').unwrap_or(dacl.len());
    let flags = &dacl[..open];
    let protected = flags.contains('P');
    let mut aces = BTreeSet::new();
    let mut rest = &dacl[open..];
    while let Some(body) = rest.strip_prefix('(') {
        let close = body.find(')').ok_or_else(unreadable)?;
        let fields: Vec<&str> = body[..close].split(';').collect();
        let [kind, ace_flags, rights, object, inherited_object, sid] = fields[..] else {
            return Err(unreadable());
        };
        if !object.is_empty() || !inherited_object.is_empty() {
            return Err(unreadable());
        }
        aces.insert(Ace {
            kind: kind.to_owned(),
            flags: split_pairs(ace_flags),
            rights: rights_mask(rights).ok_or_else(unreadable)?,
            trustee: trustee(sid),
        });
        rest = &body[close + 1..];
    }
    if !rest.is_empty() && !rest.starts_with("S:") {
        return Err(unreadable());
    }
    Ok((protected, aces))
}

/// Whether the DACL read back (`sddl`, as `ConvertSecurityDescriptorToStringSecurityDescriptorW`
/// prints it) is exactly `access`: protected, those ACEs and no other — an inherited ACE (`ID`), a
/// deny, another trustee or other rights are all a mismatch.
pub fn dacl_matches(access: KeyAccess, sddl: &str) -> Result<(), DaclMismatch> {
    let (protected, aces) = parse_dacl(sddl)?;
    if !protected {
        return Err(DaclMismatch::NotProtected);
    }
    let wanted = access.aces();
    if aces == wanted {
        return Ok(());
    }
    let show = |ace: &Ace| {
        format!(
            "({};{};{:#x};{})",
            ace.kind,
            ace.flags.concat(),
            ace.rights,
            ace.trustee
        )
    };
    Err(DaclMismatch::Aces {
        missing: wanted.difference(&aces).map(show).collect(),
        extra: aces.difference(&wanted).map(show).collect(),
    })
}

// ---- the version ----------------------------------------------------------------------------

/// The `RecordVersion` to write: never lower than the one already there (rule 4).
#[must_use]
pub fn version_to_write(existing: Option<u32>, ours: u32) -> u32 {
    existing.map_or(ours, |existing| existing.max(ours))
}

// ---- the store and the write-ahead rule -------------------------------------------------------

/// A journal store failed: the call and its Windows error code (or 0 for a read-back mismatch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    /// A registry call failed.
    Os {
        /// The call.
        call: &'static str,
        /// The Windows error code.
        code: u32,
    },
    /// A value read back is not what was written: the store cannot be trusted with the step.
    ReadBack {
        /// The value's name.
        name: String,
    },
    /// The key's DACL is not the one wanted, even after it was set.
    Dacl(DaclMismatch),
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os { call, code } => write!(f, "{call} failed (Windows error {code})"),
            Self::ReadBack { name } => write!(f, "{name} did not read back as written"),
            Self::Dacl(mismatch) => write!(f, "{mismatch}"),
        }
    }
}

impl std::error::Error for JournalError {}

/// Where a journal's values live: the protected key ([`ProtectedKey`]) or a test's fake.
pub trait JournalStore {
    /// The value `name`, `None` when absent (or of a type the record does not use).
    fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError>;
    /// Write `value` as `name`.
    fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError>;
    /// Delete `name`; an absent value is not an error (idempotent).
    fn delete(&mut self, name: &str) -> Result<(), JournalError>;
    /// Make every write so far durable (`RegFlushKey`).
    fn flush(&mut self) -> Result<(), JournalError>;
}

/// A step failed: its intent could not be recorded (so it did not run), or it ran and failed.
#[derive(Debug, PartialEq, Eq)]
pub enum StepError<E> {
    /// The intent was not recorded; the step did not run.
    Journal(JournalError),
    /// The step ran and failed; its intent stays in the journal for the undo.
    Step(E),
}

/// The write-ahead rule over a store.
#[derive(Debug)]
pub struct WriteAhead<S> {
    store: S,
}

impl<S: JournalStore> WriteAhead<S> {
    /// A journal over `store`.
    pub const fn new(store: S) -> Self {
        Self { store }
    }

    /// The store, to read the record through.
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Give the store back.
    pub fn into_store(self) -> S {
        self.store
    }

    /// Write `values`, flush, and read each back: the journal now says this, durably.
    pub fn record(&mut self, values: &[(&str, RegValue)]) -> Result<(), JournalError> {
        for (name, value) in values {
            self.store.write(name, value)?;
        }
        self.store.flush()?;
        for (name, value) in values {
            if self.store.read(name)?.as_ref() != Some(value) {
                return Err(JournalError::ReadBack {
                    name: (*name).to_owned(),
                });
            }
        }
        Ok(())
    }

    /// The whole journal as `values` says it, for the names in `known`: every name of `known` that
    /// `values` does not list is deleted, then `values` are written, flushed and read back, and
    /// each deleted name must read back absent. A value the caller cleared (an absent field) so
    /// never lingers from an earlier write; names outside `known` (a later version's) are left
    /// alone.
    pub fn record_exactly(
        &mut self,
        values: &[(&str, RegValue)],
        known: &[&str],
    ) -> Result<(), JournalError> {
        let cleared: Vec<&str> = known
            .iter()
            .copied()
            .filter(|name| !values.iter().any(|(n, _)| n == name))
            .collect();
        for name in &cleared {
            self.store.delete(name)?;
        }
        self.record(values)?;
        for name in cleared {
            if self.store.read(name)?.is_some() {
                return Err(JournalError::ReadBack {
                    name: name.to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Whether the journal already says `name = value`: a step that recorded it as done is not
    /// run again by a recovery (rule 2).
    pub fn done(&self, name: &str, value: &RegValue) -> Result<bool, JournalError> {
        Ok(self.store.read(name)?.as_ref() == Some(value))
    }

    /// Rule 1: record `intent` (written, flushed, read back), and only then run `act`. A failed
    /// record runs nothing; a failed step leaves its intent for the undo.
    pub fn step<T, E>(
        &mut self,
        intent: &[(&str, RegValue)],
        act: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, StepError<E>> {
        self.record(intent).map_err(StepError::Journal)?;
        act().map_err(StepError::Step)
    }

    /// Delete `names` and flush: the values a finished undo or a removal no longer needs.
    pub fn forget(&mut self, names: &[&str]) -> Result<(), JournalError> {
        for name in names {
            self.store.delete(name)?;
        }
        self.store.flush()
    }
}

// ---- the real store ---------------------------------------------------------------------------

/// A Windows error as the store reports it.
fn os(call: &'static str, code: WIN32_ERROR) -> JournalError {
    JournalError::Os { call, code: code.0 }
}

/// A security descriptor made from SDDL, freed when dropped.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    #[allow(unsafe_code)]
    fn from_sddl(sddl: &str) -> Result<Self, JournalError> {
        let text = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `text` is a NUL-terminated wide string that outlives the call; the descriptor is
        // allocated by the call and freed in `Drop`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(text.as_ptr()),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }
        .map_err(|error| JournalError::Os {
            call: "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            code: error.code().0.cast_unsigned() & 0xFFFF,
        })?;
        Ok(Self(descriptor))
    }

    /// Its DACL as SDDL.
    #[allow(unsafe_code)]
    fn dacl_sddl(descriptor: PSECURITY_DESCRIPTOR) -> Result<String, JournalError> {
        let mut text = PWSTR::null();
        // SAFETY: a valid descriptor; the string is allocated by the call and freed below.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &raw mut text,
                None,
            )
        }
        .map_err(|error| JournalError::Os {
            call: "ConvertSecurityDescriptorToStringSecurityDescriptorW",
            code: error.code().0.cast_unsigned() & 0xFFFF,
        })?;
        // SAFETY: a NUL-terminated wide string the call allocated.
        let sddl = unsafe { text.to_string() }.unwrap_or_default();
        // SAFETY: allocated with LocalAlloc by the call, freed once.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        Ok(sddl)
    }
}

impl Drop for Descriptor {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: allocated with LocalAlloc by the SDDL conversion, freed once.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// `access`'s DACL turned into a descriptor and printed back by Windows: what a key set to it
/// reads back as. In memory only.
pub fn round_trip(access: KeyAccess) -> Result<String, JournalError> {
    let descriptor = Descriptor::from_sddl(access.sddl())?;
    Descriptor::dacl_sddl(descriptor.0)
}

/// A journal's key under `HKLM` (64-bit view), opened for writing with its DACL verified. Closed
/// when dropped.
#[derive(Debug)]
pub struct ProtectedKey {
    key: HKEY,
    /// Whether this open created it.
    created: bool,
}

impl ProtectedKey {
    /// Create or open `HKLM\<path>` with `access`'s DACL (rule 3): created with it; an existing
    /// key whose DACL differs is reset; then the DACL is read back, and a key that still differs
    /// is closed and refused. Needs an elevated token.
    #[allow(unsafe_code)]
    pub fn open(path: &str, access: KeyAccess) -> Result<Self, JournalError> {
        let descriptor = Descriptor::from_sddl(access.sddl())?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: descriptor.0.0,
            bInheritHandle: false.into(),
        };
        let subkey = wide(path);
        let mut key = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        // SAFETY: every pointer is to a local or a buffer that outlives the call.
        let result = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS | KEY_WOW64_64KEY,
                Some(&raw const attributes),
                &raw mut key,
                Some(&raw mut disposition),
            )
        };
        if result != ERROR_SUCCESS {
            return Err(os("RegCreateKeyExW", result));
        }
        let opened = Self {
            key,
            created: disposition == REG_CREATED_NEW_KEY,
        };
        if dacl_matches(access, &opened.dacl()?).is_err() {
            // SAFETY: our open key and a valid descriptor.
            let result = unsafe {
                RegSetKeySecurity(
                    opened.key,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    descriptor.0,
                )
            };
            if result != ERROR_SUCCESS {
                return Err(os("RegSetKeySecurity", result));
            }
        }
        dacl_matches(access, &opened.dacl()?).map_err(JournalError::Dacl)?;
        Ok(opened)
    }

    /// Whether this open created the key: a run that created it records that, so that its own
    /// rollback removes it (the APO design §4.2's `JournalCreatedBy`).
    #[must_use]
    pub const fn created(&self) -> bool {
        self.created
    }

    /// The key's DACL as SDDL, read back from the registry.
    #[allow(unsafe_code)]
    pub fn dacl(&self) -> Result<String, JournalError> {
        let mut size = 0_u32;
        // SAFETY: a size query on our open key.
        let result =
            unsafe { RegGetKeySecurity(self.key, DACL_SECURITY_INFORMATION, None, &raw mut size) };
        if result != ERROR_INSUFFICIENT_BUFFER && result != ERROR_SUCCESS {
            return Err(os("RegGetKeySecurity", result));
        }
        let mut buffer = vec![0_u8; size as usize];
        // SAFETY: `buffer` holds `size` bytes, the size the query asked for.
        let result = unsafe {
            RegGetKeySecurity(
                self.key,
                DACL_SECURITY_INFORMATION,
                Some(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast())),
                &raw mut size,
            )
        };
        if result != ERROR_SUCCESS {
            return Err(os("RegGetKeySecurity", result));
        }
        Descriptor::dacl_sddl(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast()))
    }

    /// Delete `HKLM\<path>` (64-bit view), which must have no subkeys; an absent key is not an
    /// error. The record exists only while CrossFX owns something.
    #[allow(unsafe_code)]
    pub fn delete_key(path: &str) -> Result<(), JournalError> {
        let subkey = wide(path);
        // SAFETY: a NUL-terminated wide string that outlives the call.
        let result = unsafe {
            RegDeleteKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                KEY_WOW64_64KEY.0,
                None,
            )
        };
        if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(os("RegDeleteKeyExW", result))
        }
    }
}

/// Write `HKLM\<path>` `name` = `value` (64-bit view) outside any journal, the key created where
/// it is missing with the DACL it inherits and **never changed** where it exists: for the values
/// beside the record that outlive it — the installers' key `HKLM\SOFTWARE\CrossFX` with
/// `FxvadOutcome` and `FxvadOutcomeTime` (driver design rev 3 §3.2 item 8). Flushed before it
/// returns. Needs an elevated token.
#[allow(unsafe_code)]
pub fn set_machine_value(path: &str, name: &str, value: &RegValue) -> Result<(), JournalError> {
    let subkey = wide(path);
    let mut key = HKEY::default();
    // SAFETY: every pointer is to a local or a buffer that outlives the call; no security
    // attributes, so an existing key's DACL is left as it is.
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            None,
            &raw mut key,
            None,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(os("RegCreateKeyExW", result));
    }
    let name = wide(name);
    let (kind, bytes) = encode(value);
    // SAFETY: our open key; `name` and `bytes` outlive the call.
    let written = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, kind, Some(&bytes)) };
    // SAFETY: our open key.
    let flushed = unsafe { RegFlushKey(key) };
    // SAFETY: our open key, closed once.
    let _ = unsafe { RegCloseKey(key) };
    if written != ERROR_SUCCESS {
        return Err(os("RegSetValueExW", written));
    }
    if flushed != ERROR_SUCCESS {
        return Err(os("RegFlushKey", flushed));
    }
    Ok(())
}

impl Drop for ProtectedKey {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: our open key, closed once.
        let _ = unsafe { RegCloseKey(self.key) };
    }
}

/// `value`'s registry type and bytes.
fn encode(value: &RegValue) -> (REG_VALUE_TYPE, Vec<u8>) {
    let utf16 = |text: &str| -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    match value {
        RegValue::Dword(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
        RegValue::Qword(n) => (REG_QWORD, n.to_le_bytes().to_vec()),
        RegValue::Sz(text) => (REG_SZ, utf16(text)),
        RegValue::MultiSz(list) => {
            let mut bytes: Vec<u8> = list.iter().flat_map(|line| utf16(line)).collect();
            bytes.extend_from_slice(&[0, 0]);
            (REG_MULTI_SZ, bytes)
        }
    }
}

/// The value of `kind` stored as `bytes`; `None` for a type the record does not use or a
/// malformed one.
fn decode(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<RegValue> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = |units: &[u16]| {
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        String::from_utf16(&units[..end]).ok()
    };
    match kind {
        REG_DWORD => Some(RegValue::Dword(u32::from_le_bytes(bytes.try_into().ok()?))),
        REG_QWORD => Some(RegValue::Qword(u64::from_le_bytes(bytes.try_into().ok()?))),
        REG_SZ => text(&units).map(RegValue::Sz),
        REG_MULTI_SZ => {
            let mut list = Vec::new();
            for line in units.split(|&u| u == 0) {
                if line.is_empty() {
                    break;
                }
                list.push(String::from_utf16(line).ok()?);
            }
            Some(RegValue::MultiSz(list))
        }
        _ => None,
    }
}

impl JournalStore for ProtectedKey {
    #[allow(unsafe_code)]
    fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError> {
        let name = wide(name);
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0_u32;
        // SAFETY: a size query; `name` outlives the call.
        let result = unsafe {
            RegQueryValueExW(
                self.key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut kind),
                None,
                Some(&raw mut size),
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if result != ERROR_SUCCESS && result != ERROR_MORE_DATA {
            return Err(os("RegQueryValueExW", result));
        }
        let mut buffer = vec![0_u8; size as usize];
        // SAFETY: `buffer` holds `size` bytes, the size the query asked for.
        let result = unsafe {
            RegQueryValueExW(
                self.key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut kind),
                Some(buffer.as_mut_ptr()),
                Some(&raw mut size),
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if result != ERROR_SUCCESS {
            return Err(os("RegQueryValueExW", result));
        }
        buffer.truncate(size as usize);
        Ok(decode(kind, &buffer))
    }

    #[allow(unsafe_code)]
    fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError> {
        let name = wide(name);
        let (kind, bytes) = encode(value);
        // SAFETY: `name` and `bytes` outlive the call.
        let result =
            unsafe { RegSetValueExW(self.key, PCWSTR(name.as_ptr()), None, kind, Some(&bytes)) };
        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(os("RegSetValueExW", result))
        }
    }

    #[allow(unsafe_code)]
    fn delete(&mut self, name: &str) -> Result<(), JournalError> {
        let name = wide(name);
        // SAFETY: `name` outlives the call.
        let result = unsafe { RegDeleteValueW(self.key, PCWSTR(name.as_ptr())) };
        if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(os("RegDeleteValueW", result))
        }
    }

    #[allow(unsafe_code)]
    fn flush(&mut self) -> Result<(), JournalError> {
        // SAFETY: our open key.
        let result = unsafe { RegFlushKey(self.key) };
        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(os("RegFlushKey", result))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use crossfx_core::fxvad::{RECORD_VERSION, value};

    use super::*;

    // ---- the DACL ------------------------------------------------------------------------------

    #[test]
    fn the_wanted_dacls_match_themselves() {
        assert_eq!(dacl_matches(RECORD_ACCESS, RECORD_ACCESS.sddl()), Ok(()));
        assert_eq!(dacl_matches(ADMIN_ONLY, ADMIN_ONLY.sddl()), Ok(()));
    }

    #[test]
    fn windows_prints_the_wanted_dacls_back_as_they_match() {
        // In memory: the descriptor Windows makes from the SDDL, printed back by Windows, is what
        // `ProtectedKey::open` will read back from a key set to it.
        for access in [RECORD_ACCESS, ADMIN_ONLY] {
            let printed = round_trip(access).expect("round trip");
            assert_eq!(dacl_matches(access, &printed), Ok(()), "{printed}");
        }
    }

    #[test]
    fn the_same_aces_in_other_spellings_match() {
        let spelled = "D:PAI(A;CI;0xf003f;;;S-1-5-32-544)(A;CI;KR;;;S-1-5-32-545)(A;CI;KA;;;SY)";
        assert_eq!(dacl_matches(RECORD_ACCESS, spelled), Ok(()));
        let with_sacl = "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)S:(ML;;NW;;;HI)";
        assert_eq!(dacl_matches(ADMIN_ONLY, with_sacl), Ok(()));
    }

    #[test]
    fn an_inherited_dacl_is_refused() {
        let inherited = "D:(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)";
        assert_eq!(
            dacl_matches(RECORD_ACCESS, inherited),
            Err(DaclMismatch::NotProtected)
        );
        let ai_only = "D:AI(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)";
        assert_eq!(
            dacl_matches(RECORD_ACCESS, ai_only),
            Err(DaclMismatch::NotProtected)
        );
    }

    #[test]
    fn every_other_ace_is_a_mismatch() {
        for wrong in [
            // Users may write.
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KA;;;BU)",
            // An extra trustee: Everyone, Interactive, Authenticated users.
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;CI;KR;;;WD)",
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;;KR;;;IU)",
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;CI;KR;;;AU)",
            // An inherited ACE beside the right ones.
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;CIID;KA;;;BA)",
            // Not container-inherit.
            "D:P(A;;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)",
            // Users missing, a deny ACE, a capability SID.
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)",
            "D:P(D;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)",
            "D:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)(A;CI;KR;;;S-1-15-2-1)",
        ] {
            assert!(
                matches!(
                    dacl_matches(RECORD_ACCESS, wrong),
                    Err(DaclMismatch::Aces { .. })
                ),
                "{wrong}"
            );
        }
        // The admin-only journal refuses the record's Users read.
        assert!(dacl_matches(ADMIN_ONLY, RECORD_ACCESS.sddl()).is_err());
    }

    #[test]
    fn unreadable_sddl_is_a_mismatch_never_a_match() {
        for broken in [
            "",
            "O:BA",
            "D:P(A;CI;KA;;;SY",
            "D:P(A;CI;KA;;SY)",
            "D:P(A;CI;ZZ;;;SY)(A;CI;KA;;;BA)",
            "D:P(OA;CI;KA;bf967aba-0de6-11d0-a285-00aa003049e2;;;SY)",
            "D:P(A;CI;KA;;;SY)junk",
        ] {
            assert!(
                matches!(
                    dacl_matches(ADMIN_ONLY, broken),
                    Err(DaclMismatch::Unreadable(_))
                ),
                "{broken:?}"
            );
        }
    }

    // ---- the version ---------------------------------------------------------------------------

    #[test]
    fn the_record_version_is_never_lowered() {
        assert_eq!(version_to_write(None, RECORD_VERSION), RECORD_VERSION);
        assert_eq!(
            version_to_write(Some(RECORD_VERSION), RECORD_VERSION),
            RECORD_VERSION
        );
        // A later CrossFX's record: an older setup keeps its version.
        assert_eq!(
            version_to_write(Some(RECORD_VERSION + 3), RECORD_VERSION),
            RECORD_VERSION + 3
        );
        assert_eq!(version_to_write(Some(0), RECORD_VERSION), RECORD_VERSION);
    }

    // ---- the write-ahead rule --------------------------------------------------------------------

    /// A store in memory that can be told to fail, to lie on read-back, and that counts flushes.
    #[derive(Default)]
    struct Fake {
        values: BTreeMap<String, RegValue>,
        durable: Rc<RefCell<BTreeMap<String, RegValue>>>,
        fail_write: Option<String>,
        lie_on: Option<String>,
        flushes: Cell<u32>,
    }

    impl JournalStore for Fake {
        fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError> {
            if self.lie_on.as_deref() == Some(name) {
                return Ok(Some(RegValue::Sz("tampered".into())));
            }
            Ok(self.values.get(name).cloned())
        }

        fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError> {
            if self.fail_write.as_deref() == Some(name) {
                return Err(JournalError::Os {
                    call: "RegSetValueExW",
                    code: 5,
                });
            }
            self.values.insert(name.to_owned(), value.clone());
            Ok(())
        }

        fn delete(&mut self, name: &str) -> Result<(), JournalError> {
            self.values.remove(name);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), JournalError> {
            self.flushes.set(self.flushes.get() + 1);
            *self.durable.borrow_mut() = self.values.clone();
            Ok(())
        }
    }

    fn sz(text: &str) -> RegValue {
        RegValue::Sz(text.into())
    }

    #[test]
    fn the_intent_is_durable_before_the_step_runs() {
        let store = Fake::default();
        let durable = Rc::clone(&store.durable);
        let mut journal = WriteAhead::new(store);
        let mut seen = None;
        journal
            .step::<_, ()>(
                &[
                    (value::STATE, sz("Installing")),
                    (value::DEVICE_INSTANCE_ID, sz(r"ROOT\MEDIA\0001")),
                ],
                || {
                    // What a crash at this instant would leave behind.
                    seen = Some(durable.borrow().clone());
                    Ok(())
                },
            )
            .expect("ran");
        let seen = seen.expect("the step ran");
        assert_eq!(seen.get(value::STATE), Some(&sz("Installing")));
        assert_eq!(
            seen.get(value::DEVICE_INSTANCE_ID),
            Some(&sz(r"ROOT\MEDIA\0001"))
        );
        assert_eq!(journal.store().flushes.get(), 1);
    }

    #[test]
    fn an_intent_that_cannot_be_written_runs_nothing() {
        let mut journal = WriteAhead::new(Fake {
            fail_write: Some(value::DEVICE_INSTANCE_ID.into()),
            ..Fake::default()
        });
        let mut ran = false;
        let result = journal.step::<(), ()>(
            &[
                (value::DEVNODE_STEP, sz("Created")),
                (value::DEVICE_INSTANCE_ID, sz(r"ROOT\MEDIA\0001")),
            ],
            || {
                ran = true;
                Ok(())
            },
        );
        assert!(matches!(
            result,
            Err(StepError::Journal(JournalError::Os { .. }))
        ));
        assert!(!ran);
    }

    #[test]
    fn an_intent_that_does_not_read_back_runs_nothing() {
        let mut journal = WriteAhead::new(Fake {
            lie_on: Some(value::STATE.into()),
            ..Fake::default()
        });
        let mut ran = false;
        let result = journal.step::<(), ()>(&[(value::STATE, sz("Installing"))], || {
            ran = true;
            Ok(())
        });
        assert_eq!(
            result,
            Err(StepError::Journal(JournalError::ReadBack {
                name: value::STATE.into()
            }))
        );
        assert!(!ran);
    }

    #[test]
    fn a_failed_step_keeps_its_intent_for_the_undo() {
        let mut journal = WriteAhead::new(Fake::default());
        let result = journal.step::<(), &str>(&[(value::STATE, sz("Installing"))], || {
            Err("DIF_REGISTERDEVICE failed")
        });
        assert_eq!(result, Err(StepError::Step("DIF_REGISTERDEVICE failed")));
        assert_eq!(
            journal.store().durable.borrow().get(value::STATE),
            Some(&sz("Installing"))
        );
    }

    #[test]
    fn a_step_recorded_as_done_is_recognised_on_recovery() {
        let mut journal = WriteAhead::new(Fake::default());
        journal
            .record(&[(value::DEVNODE_STEP, sz("Registered"))])
            .expect("recorded");
        assert_eq!(
            journal.done(value::DEVNODE_STEP, &sz("Registered")),
            Ok(true)
        );
        assert_eq!(journal.done(value::DEVNODE_STEP, &sz("Tagged")), Ok(false));
        assert_eq!(journal.done(value::STATE, &sz("Installed")), Ok(false));
    }

    #[test]
    fn forgetting_is_idempotent_and_durable() {
        let mut journal = WriteAhead::new(Fake::default());
        journal
            .record(&[(value::PREVIOUS, sz("oem5.inf;14.1.0.0;2021-03-17"))])
            .expect("recorded");
        journal.forget(&[value::PREVIOUS]).expect("forgotten");
        journal.forget(&[value::PREVIOUS]).expect("again");
        assert!(journal.store().durable.borrow().is_empty());
    }

    #[test]
    fn recording_exactly_deletes_a_cleared_value_and_keeps_unknown_ones() {
        let mut journal = WriteAhead::new(Fake::default());
        journal
            .record(&[
                (value::STATE, sz("Updating")),
                (value::PREVIOUS, sz("oem5.inf;14.1.0.0;2021-03-17")),
                ("LaterVersionsValue", sz("kept")),
            ])
            .expect("recorded");
        journal
            .record_exactly(
                &[(value::STATE, sz("Installed"))],
                &[value::STATE, value::PREVIOUS],
            )
            .expect("recorded exactly");
        let durable = journal.store().durable.borrow().clone();
        assert_eq!(durable.get(value::STATE), Some(&sz("Installed")));
        assert_eq!(durable.get(value::PREVIOUS), None, "the cleared value went");
        assert_eq!(durable.get("LaterVersionsValue"), Some(&sz("kept")));
    }

    #[test]
    fn recording_exactly_fails_when_a_cleared_value_does_not_go() {
        let mut journal = WriteAhead::new(Fake {
            lie_on: Some(value::PREVIOUS.into()),
            ..Fake::default()
        });
        assert_eq!(
            journal.record_exactly(
                &[(value::STATE, sz("Installed"))],
                &[value::STATE, value::PREVIOUS]
            ),
            Err(JournalError::ReadBack {
                name: value::PREVIOUS.into()
            })
        );
    }

    // ---- the value encoding ---------------------------------------------------------------------

    #[test]
    fn every_record_value_type_encodes_and_decodes() {
        for value in [
            RegValue::Dword(30),
            RegValue::Qword(0x01DB_4C2E_8F00_0000),
            RegValue::Sz("Installing".into()),
            RegValue::Sz(String::new()),
            RegValue::Sz("Программы — CrossFX".into()),
            RegValue::MultiSz(vec![
                "console={0.0.0.00000000}.{a}".into(),
                "multimedia=".into(),
            ]),
            RegValue::MultiSz(Vec::new()),
        ] {
            let (kind, bytes) = encode(&value);
            // An empty string inside a MULTI_SZ ends the list, so a list never holds one; this one
            // holds "multimedia=", which is not empty.
            assert_eq!(decode(kind, &bytes), Some(value));
        }
    }

    #[test]
    fn malformed_values_decode_as_none() {
        assert_eq!(decode(REG_DWORD, &[1, 2, 3]), None);
        assert_eq!(decode(REG_QWORD, &[0; 4]), None);
        assert_eq!(decode(REG_VALUE_TYPE(3), &[0; 4]), None);
        // An SZ without its terminator still reads (the registry does not enforce one).
        assert_eq!(decode(REG_SZ, &[b'x', 0]), Some(RegValue::Sz("x".into())));
    }
}
