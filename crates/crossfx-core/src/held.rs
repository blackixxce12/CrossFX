//! A file another program has open without sharing it.
//!
//! On Windows a program can open a file and deny everyone else reading it — a backup tool, an
//! antivirus scan, a sync client, an editor — and the read then fails with
//! `ERROR_SHARING_VIOLATION` (32), or with `ERROR_LOCK_VIOLATION` (33) for a locked byte range.
//! Both pass in a moment, and neither says anything about what the file holds. So the loaders
//! ([`crate::Settings::load_from`], [`crate::AppRules::load_from`]) wait a little for the holder
//! to let go ([`read_to_string`]), and when it does not, they neither move the file aside as
//! broken nor let a save replace it: the user's file is all there, and the defaults CrossFX runs
//! on meanwhile are not what the user chose. The path is remembered as [`left_unread`], with the
//! text of what the load gave instead.
//!
//! A save over such a file ([`merge_if_unread`]) reads it again. While it is still held, the save
//! is refused. Once it can be read, what changed since the load (or since the last such save) is
//! written into the user's file, and everything else in it stays as the user had it: the
//! session's changes are kept, and so is the file. What the session did by itself is no change of
//! the user's: the devices it learned go into the base ([`by_itself`]), and the application store
//! repeats its operations on the user's file instead of merging two lists (`AppRules::save_to`,
//! which reads the file with [`read_unread`]). The next load that reads the file ends all
//! this ([`read_after_all`]). Unix has no such locks; there nothing here ever applies.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How many times [`read_to_string`] tries a held file before it gives up.
const TRIES: u32 = 5;

/// The wait between two of those tries: about half a second in all.
const PAUSE: Duration = Duration::from_millis(100);

/// The files a load found held and left unread.
static UNREAD: Mutex<Vec<Unread>> = Mutex::new(Vec::new());

/// A file a load found held and left unread.
struct Unread {
    path: PathBuf,
    /// The TOML text of what this run last wrote into it, or of what the load gave in its place,
    /// with what the run changed by itself since ([`by_itself`]): the base a save's changes are
    /// told from.
    base: String,
    /// How many of the store's operations are in the file already ([`replayed`]).
    replayed: usize,
}

/// Whether `err` says another program has the file open without sharing it, or has locked a
/// part of it: an error that passes, not one about the file.
#[must_use]
pub fn is_held(err: &io::Error) -> bool {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION. The same numbers are EPIPE and EDOM on
    // Unix, which a read of a regular file never gives anyway.
    cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33))
}

/// [`std::fs::read_to_string`], tried again a few times while the file is [held](is_held).
///
/// # Errors
///
/// What the last read gave.
pub fn read_to_string(path: &Path) -> io::Result<String> {
    let mut tries = 1;
    loop {
        match std::fs::read_to_string(path) {
            Err(err) if is_held(&err) && tries < TRIES => {
                tries += 1;
                std::thread::sleep(PAUSE);
            }
            read => return read,
        }
    }
}

fn unread() -> std::sync::MutexGuard<'static, Vec<Unread>> {
    UNREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Remember that the file at `path` is there but was held when it was to be loaded, and that
/// `loaded` (TOML) is what the load gave instead: until a load reads it ([`read_after_all`]),
/// every save over it goes through [`merge_if_unread`].
pub fn left_unread(path: &Path, loaded: &str) {
    let mut unread = unread();
    unread.retain(|known| known.path != path);
    unread.push(Unread {
        path: path.to_path_buf(),
        base: loaded.to_owned(),
        replayed: 0,
    });
}

/// A load read the file at `path`: saves replace it again.
pub fn read_after_all(path: &Path) {
    unread().retain(|known| known.path != path);
}

/// Whether the file at `path` is [left unread](left_unread): the running instance is on
/// defaults where the user's file may say otherwise.
#[must_use]
pub fn is_left_unread(path: &Path) -> bool {
    unread().iter().any(|known| known.path == path)
}

/// How the entries of one top-level array of a file are told apart, for [`merge`]: `key` names
/// the entry a TOML value is (`None` for one that names nothing, which a hand edit can leave),
/// and two entries with one name are the same entry, of which the file keeps one.
#[derive(Debug, Clone, Copy)]
pub struct Keyed {
    /// The array's key at the file's top level.
    pub array: &'static str,
    /// The name of the entry a value is.
    pub key: fn(&toml::Value) -> Option<String>,
}

/// What a save of `ours` (TOML) over the file at `path` writes. `None` when the file is not
/// [left unread](left_unread): `ours`, as it is. Otherwise the file is read again, and the
/// answer is the user's file with what changed in `ours` since the load, or since the save last
/// recorded with [`merged`], written into it ([`merge`], with `keyed` naming the arrays whose
/// entries are told apart by a key). Call [`merged`] with `ours` once that is written.
///
/// # Errors
///
/// [`io::ErrorKind::ResourceBusy`] while the file is still held; what the read gave when it
/// fails otherwise; [`io::ErrorKind::InvalidData`] when the file is not TOML (the next load sets
/// it aside, as it does any broken file).
pub fn merge_if_unread(path: &Path, ours: &str, keyed: &[Keyed]) -> io::Result<Option<String>> {
    let Some(theirs) = read_unread(path)? else {
        return Ok(None);
    };
    let base = unread()
        .iter()
        .find(|known| known.path == path)
        .map(|known| known.base.clone())
        .unwrap_or_default();
    merge(&base, ours, &theirs, keyed)
        .map(Some)
        .ok_or_else(|| not_ours_to_write(path))
}

/// The text of the file at `path`, when it is [left unread](left_unread): what a save has to write
/// its changes into. `None` when it is not, or when it has gone since: the save writes it whole.
///
/// # Errors
///
/// [`io::ErrorKind::ResourceBusy`] while the file is still held; what the read gave when it
/// fails otherwise.
pub fn read_unread(path: &Path) -> io::Result<Option<String>> {
    if !is_left_unread(path) {
        return Ok(None);
    }
    match read_to_string(path) {
        Ok(theirs) => Ok(Some(theirs)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            // Gone: nothing of the user's is left to keep.
            read_after_all(path);
            Ok(None)
        }
        Err(err) if is_held(&err) => Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!(
                "{} is in use by another program; it is not replaced before CrossFX has read it \
                 ({err})",
                path.display()
            ),
        )),
        Err(err) => Err(err),
    }
}

/// The [`io::ErrorKind::InvalidData`] of a save into a [left unread](left_unread) file that does
/// not parse.
pub(crate) fn not_ours_to_write(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "{} is not a TOML file CrossFX can write its changes into",
            path.display()
        ),
    )
}

/// How many of the operations of the store at `path` a save has repeated on the file already
/// since it was [left unread](left_unread).
#[must_use]
pub(crate) fn replayed(path: &Path) -> usize {
    unread()
        .iter()
        .find(|known| known.path == path)
        .map_or(0, |known| known.replayed)
}

/// The first `count` operations of the store at `path` are in the file now.
pub(crate) fn set_replayed(path: &Path, count: usize) {
    if let Some(known) = unread().iter_mut().find(|known| known.path == path) {
        known.replayed = count;
    }
}

/// The program itself, not the user, changed `before` to `after` (TOML): nothing a save may take
/// for the user's change, so it goes into the base the next save tells them from. Nothing happens
/// when the file at `path` is not [left unread](left_unread).
pub fn by_itself(path: &Path, before: &str, after: &str, keyed: &[Keyed]) {
    if let Some(known) = unread().iter_mut().find(|known| known.path == path)
        && let Some(base) = merge(before, after, &known.base, keyed)
    {
        known.base = base;
    }
}

/// `ours` (TOML) is now in the file at `path`, as far as this run's changes go: the next save's
/// changes are told from it.
pub fn merged(path: &Path, ours: &str) {
    if let Some(known) = unread().iter_mut().find(|known| known.path == path) {
        ours.clone_into(&mut known.base);
    }
}

/// `theirs` with what changed from `base` to `ours` written into it, as TOML; `None` when one of
/// the three is not a TOML document.
///
/// A key whose value `ours` changed takes that value, a key `ours` dropped goes, and every other
/// key keeps the value `theirs` gives it. Tables are merged key by key: one `ours` no longer has at
/// all is one whose keys all went, and it stays while `theirs` has others in it.
///
/// An array `keyed` names is a list of entries, each told apart by its key, and is merged entry
/// by entry, in the order `theirs` has them: an entry `ours` changed or added takes the keys
/// `ours` changed in it, in its place, and keeps its others; one `ours` dropped goes, and every
/// other entry is `theirs`'s. An entry only `ours` has, and changed, goes in after the one before it in `ours` (first when there is none), and
/// when `ours` reordered the entries `base` had, those of `ours` take `ours`'s order in the
/// places they hold. A list `ours` no longer has at all is one whose entries all went. So a ranked list such as the remembered devices keeps one entry per device,
/// and the user's ranking, beside what this session changed.
///
/// Any other array `ours` changed is `ours`'s elements followed by those only `theirs` has (in
/// neither `base` nor `ours`).
#[must_use]
pub fn merge(base: &str, ours: &str, theirs: &str, keyed: &[Keyed]) -> Option<String> {
    let base: toml::Table = toml::from_str(base).ok()?;
    let ours: toml::Table = toml::from_str(ours).ok()?;
    let mut theirs: toml::Table = toml::from_str(theirs).ok()?;
    merge_tables(&base, &ours, &mut theirs, keyed);
    toml::to_string_pretty(&theirs).ok()
}

fn merge_tables(base: &toml::Table, ours: &toml::Table, theirs: &mut toml::Table, keyed: &[Keyed]) {
    for (key, was) in base {
        if ours.contains_key(key) {
            continue;
        }
        // A list written only when it has entries, now empty: the entries this session dropped go,
        // and the user's others stay.
        if let (Some(keyed), toml::Value::Array(was), Some(toml::Value::Array(other))) = (
            keyed.iter().find(|keyed| keyed.array == key),
            was,
            theirs.get(key),
        ) {
            let left = merge_entries(was, &[], other, keyed.key);
            if !left.is_empty() {
                theirs.insert(key.clone(), toml::Value::Array(left));
                continue;
            }
        }
        // The same for a table: the session on a held file never saw the other keys in it, so
        // taking its last shortcut out says nothing of the user's.
        if let (toml::Value::Table(was), Some(toml::Value::Table(other))) =
            (was, theirs.get_mut(key))
        {
            merge_tables(was, &toml::Table::new(), other, &[]);
            if !other.is_empty() {
                continue;
            }
        }
        theirs.remove(key);
    }
    for (key, mine) in ours {
        let was = base.get(key);
        if was == Some(mine) {
            continue;
        }
        let merged = match (was, mine, theirs.get_mut(key)) {
            // A table new in `ours` is merged into one `theirs` has, as from an empty one: a
            // shortcut set this session leaves the user's others.
            (
                was @ (None | Some(toml::Value::Table(_))),
                toml::Value::Table(mine),
                Some(toml::Value::Table(other)),
            ) => {
                let none = toml::Table::new();
                let was = was.and_then(toml::Value::as_table).unwrap_or(&none);
                // Arrays are told apart by key only at the top level, where `keyed` names them.
                merge_tables(was, mine, other, &[]);
                continue;
            }
            (was, toml::Value::Array(mine), Some(toml::Value::Array(other))) => {
                let was = match was {
                    Some(toml::Value::Array(was)) => was.as_slice(),
                    _ => &[],
                };
                match keyed.iter().find(|keyed| keyed.array == key) {
                    Some(keyed) => toml::Value::Array(merge_entries(was, mine, other, keyed.key)),
                    None => {
                        let mut all = mine.clone();
                        all.extend(
                            other
                                .iter()
                                .filter(|value| !was.contains(value) && !mine.contains(value))
                                .cloned(),
                        );
                        toml::Value::Array(all)
                    }
                }
            }
            _ => mine.clone(),
        };
        theirs.insert(key.clone(), merged);
    }
}

/// One entry of a keyed array: `other` with the keys that changed from `was` to `now`, each
/// whole. A list inside an entry, such as a volume's channels, is one value, not two to join.
fn merge_entry(was: Option<&toml::Value>, now: &toml::Value, other: &toml::Value) -> toml::Value {
    let (Some(now), Some(other)) = (now.as_table(), other.as_table()) else {
        return now.clone();
    };
    let none = toml::Table::new();
    let was = was.and_then(toml::Value::as_table).unwrap_or(&none);
    let mut merged = other.clone();
    merged.retain(|key, _| !was.contains_key(key) || now.contains_key(key));
    for (key, value) in now {
        if was.get(key) != Some(value) {
            merged.insert(key.clone(), value.clone());
        }
    }
    toml::Value::Table(merged)
}

/// A keyed array merged entry by entry: see [`merge`].
fn merge_entries(
    was: &[toml::Value],
    mine: &[toml::Value],
    other: &[toml::Value],
    key: fn(&toml::Value) -> Option<String>,
) -> Vec<toml::Value> {
    let find = |list: &'_ [toml::Value], name: &str| {
        list.iter()
            .find(|value| key(value).as_deref() == Some(name))
            .cloned()
    };
    let position = |list: &[toml::Value], name: &str| {
        list.iter()
            .position(|value| key(value).as_deref() == Some(name))
    };

    // The user's entries, in the user's order, each as this session left it.
    let mut out: Vec<toml::Value> = Vec::with_capacity(other.len() + mine.len());
    let mut named = std::collections::HashSet::new();
    for value in other {
        let Some(name) = key(value) else {
            out.push(value.clone());
            continue;
        };
        if !named.insert(name.clone()) {
            // A repeat only a hand edit makes: the first is the entry every lookup answers with.
            continue;
        }
        match (find(was, &name), find(mine, &name)) {
            (Some(_), None) => {}
            (before, Some(now)) if before.as_ref() != Some(&now) => {
                out.push(merge_entry(before.as_ref(), &now, value));
            }
            _ => out.push(value.clone()),
        }
    }

    // The entries this session made that the file does not have, after the one before each.
    let mut after: Option<usize> = None;
    for value in mine {
        let Some(name) = key(value) else { continue };
        if let Some(at) = position(&out, &name) {
            after = Some(at);
            continue;
        }
        if named.contains(&name) || find(was, &name).as_ref() == Some(value) {
            // Dropped from the file by the user, and left as it was here: it stays dropped.
            continue;
        }
        let at = after.map_or(0, |at| at + 1);
        out.insert(at, value.clone());
        after = Some(at);
    }

    // A ranking this session changed: its entries take its order, in the places they hold.
    let shared = |list: &[toml::Value]| -> Vec<String> {
        list.iter()
            .filter_map(key)
            .filter(|name| position(was, name).is_some() && position(mine, name).is_some())
            .collect()
    };
    if shared(was) != shared(mine) {
        let order: Vec<String> = mine
            .iter()
            .filter_map(key)
            .filter(|name| position(&out, name).is_some())
            .collect();
        let places: Vec<usize> = order
            .iter()
            .filter_map(|name| position(&out, name))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let values: Vec<toml::Value> = order.iter().filter_map(|name| find(&out, name)).collect();
        for (place, value) in places.into_iter().zip(values) {
            out[place] = value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_merged_into_only_between_a_held_load_and_a_read() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        assert_eq!(merge_if_unread(&path, "a = 1\n", &[]).unwrap(), None);
        std::fs::write(&path, "a = 0\nb = 2\n").unwrap();
        left_unread(&path, "a = 0\n");
        left_unread(&path, "a = 0\n");
        assert!(is_left_unread(&path));
        assert!(!is_left_unread(&tmp.path().join("apps.toml")));
        let merged_text = merge_if_unread(&path, "a = 1\n", &[]).unwrap().unwrap();
        let table: toml::Table = toml::from_str(&merged_text).unwrap();
        assert_eq!(table["a"].as_integer(), Some(1));
        assert_eq!(table["b"].as_integer(), Some(2), "the file's own value");
        read_after_all(&path);
        assert!(!is_left_unread(&path));
        assert_eq!(merge_if_unread(&path, "a = 1\n", &[]).unwrap(), None);

        // A file that went away leaves nothing to keep.
        let gone = tmp.path().join("gone.toml");
        left_unread(&gone, "a = 0\n");
        assert_eq!(merge_if_unread(&gone, "a = 1\n", &[]).unwrap(), None);
        assert!(!is_left_unread(&gone));

        // One that is not TOML is not written over.
        let broken = tmp.path().join("broken.toml");
        std::fs::write(&broken, "a = = 1").unwrap();
        left_unread(&broken, "a = 0\n");
        let err = merge_if_unread(&broken, "a = 1\n", &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        read_after_all(&broken);
    }

    #[test]
    fn what_changed_is_written_into_the_users_file_and_nothing_else() {
        let base = "power = true\nname = \"a\"\ngone = 1\nlist = []\nkept = [1]\n\
                    [t]\nx = 1\ny = 2\n";
        let ours = "power = true\nname = \"b\"\nlist = [1]\nkept = [1]\n[t]\nx = 1\ny = 3\n";
        let theirs = "power = false\nname = \"a\"\ngone = 7\nlist = [2, 1]\nkept = [5]\n\
                      extra = 5\n[t]\nx = 9\ny = 2\n";
        let merged_text = merge(base, ours, theirs, &[]).unwrap();
        let table: toml::Table = toml::from_str(&merged_text).unwrap();
        let expected: toml::Table = toml::from_str(
            "power = false\nname = \"b\"\nlist = [1, 2]\nkept = [5]\nextra = 5\n\
             [t]\nx = 9\ny = 3\n",
        )
        .unwrap();
        assert_eq!(table, expected);
        assert_eq!(merge("a =", ours, theirs, &[]), None);
    }

    fn named(value: &toml::Value) -> Option<String> {
        value.get("id")?.as_str().map(str::to_owned)
    }

    const LIST: [Keyed; 1] = [Keyed {
        array: "list",
        key: named,
    }];

    /// The entries of `text`'s `list`, each as `id:value`.
    fn entries(text: &str) -> Vec<String> {
        let table: toml::Table = toml::from_str(text).unwrap();
        table["list"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                format!(
                    "{}:{}",
                    entry["id"].as_str().unwrap(),
                    entry.get("v").and_then(toml::Value::as_str).unwrap_or("")
                )
            })
            .collect()
    }

    fn list(items: &[(&str, &str)]) -> String {
        let mut text = String::from("list = [");
        for (id, v) in items {
            text.push_str(&format!("{{ id = \"{id}\", v = \"{v}\" }}, "));
        }
        text.push_str("]\n");
        text
    }

    #[test]
    fn a_keyed_list_keeps_one_entry_per_key_in_the_users_order() {
        // The review's case: a session on a held file remembers a preset for device X; the
        // user's file ranks A, X, B. X takes the session's preset in its place, once.
        let merged_text = merge(
            &list(&[]),
            &list(&[("X", "Music")]),
            &list(&[("A", "Rock"), ("X", "Gaming"), ("B", "")]),
            &LIST,
        )
        .unwrap();
        assert_eq!(entries(&merged_text), ["A:Rock", "X:Music", "B:"]);

        // A new entry goes in after the one before it in the session's list, or first.
        let merged_text = merge(
            &list(&[("A", "1")]),
            &list(&[("N", "0"), ("A", "1"), ("M", "2")]),
            &list(&[("C", "3"), ("A", "1"), ("B", "4")]),
            &LIST,
        )
        .unwrap();
        assert_eq!(entries(&merged_text), ["N:0", "C:3", "A:1", "M:2", "B:4"]);

        // One the session dropped goes; one it left alone keeps the user's value; one the user
        // dropped and the session left alone stays dropped; a hand edit's repeat goes.
        let merged_text = merge(
            &list(&[("A", "1"), ("B", "1"), ("C", "1")]),
            &list(&[("B", "1"), ("C", "1"), ("D", "1")]),
            &list(&[("A", "1"), ("B", "9"), ("B", "8"), ("E", "1")]),
            &LIST,
        )
        .unwrap();
        assert_eq!(entries(&merged_text), ["B:9", "D:1", "E:1"]);

        // A ranking the session changed is the session's, in the places its entries hold.
        let merged_text = merge(
            &list(&[("A", ""), ("B", "")]),
            &list(&[("B", ""), ("A", "")]),
            &list(&[("A", ""), ("C", ""), ("B", "")]),
            &LIST,
        )
        .unwrap();
        assert_eq!(entries(&merged_text), ["B:", "C:", "A:"]);

        // One the session did not reorder keeps the user's ranking.
        let merged_text = merge(
            &list(&[("A", "1"), ("B", "1")]),
            &list(&[("A", "2"), ("B", "1")]),
            &list(&[("B", "1"), ("A", "1")]),
            &LIST,
        )
        .unwrap();
        assert_eq!(entries(&merged_text), ["B:1", "A:2"]);
    }

    #[test]
    fn a_table_made_while_the_file_was_held_joins_the_one_in_it() {
        let merged = merge(
            "a = 1
",
            "a = 1
[hotkeys]
power = \"F13\"
",
            "a = 2
[hotkeys]
power = \"F14\"
window = \"F15\"
",
            &[],
        )
        .expect("TOML");
        let merged: toml::Table = toml::from_str(&merged).unwrap();
        let expected: toml::Table = toml::from_str(
            "a = 2
[hotkeys]
power = \"F13\"
window = \"F15\"
",
        )
        .unwrap();
        assert_eq!(merged, expected);
    }

    #[test]
    fn a_table_the_session_emptied_loses_what_the_session_knew_and_nothing_else() {
        let left = |base: &str, theirs: &str| -> toml::Table {
            merge(base, "a = 1\n", theirs, &[])
                .expect("TOML")
                .parse()
                .expect("TOML")
        };
        let base = "a = 1\n[t]\nx = 1\n[t.in]\ny = 1\n";
        // The user's own keys stay, at any depth.
        assert_eq!(
            left(base, "a = 1\n[t]\nx = 1\nz = 2\n[t.in]\ny = 1\nw = 3\n"),
            "a = 1\n[t]\nz = 2\n[t.in]\nw = 3\n".parse().unwrap()
        );
        // With none of them the table goes, and so does the one inside it.
        let without: toml::Table = "a = 1\n".parse().unwrap();
        assert_eq!(left(base, base), without);
        assert_eq!(left(base, "a = 1\n"), without);
        // A value that is no table in the file is one value, and goes whole.
        assert_eq!(left(base, "a = 1\nt = 5\n"), without);
    }

    #[test]
    fn a_held_settings_file_keeps_one_entry_per_device() {
        use crate::{DeviceDirection, Settings};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        let mut users = Settings::default();
        for (device, preset) in [("A", "Rock"), ("X", "Gaming"), ("B", "")] {
            users.remember_device_preset(device, device, preset, "", DeviceDirection::Output);
        }
        users.save_to(&path).unwrap();
        let defaults = Settings::load_from(&tmp.path().join("missing.toml"));
        left_unread(&path, &toml::to_string_pretty(&defaults).unwrap());

        let mut session = defaults;
        session.remember_device_preset("X", "X", "Music", "", DeviceDirection::Output);
        session.save_to(&path).unwrap();
        let again = Settings::load_from(&path);
        let ranking: Vec<(&str, &str)> = again
            .device_configs
            .iter()
            .map(|entry| (entry.device_id.as_str(), entry.preset.as_str()))
            .collect();
        assert_eq!(ranking, [("A", "Rock"), ("X", "Music"), ("B", "")]);
        read_after_all(&path);
    }

    #[test]
    fn what_a_held_session_told_of_its_devices_joins_the_users_list_and_never_replaces_it() {
        use crate::{Settings, device_notices};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        let users = Settings {
            device_notices: vec!["silent:A".to_owned(), "voice_twice:M".to_owned()],
            ..Settings::default()
        };
        users.save_to(&path).unwrap();
        let defaults = Settings::load_from(&tmp.path().join("missing.toml"));
        left_unread(&path, &toml::to_string_pretty(&defaults).unwrap());
        let in_file =
            || -> Settings { toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap() };

        let mut session = defaults;
        device_notices::add(&mut session.device_notices, "silent", "B");
        session.save_to(&path).unwrap();
        assert_eq!(
            in_file().device_notices,
            ["silent:B", "silent:A", "voice_twice:M"]
        );
        // B is heard: the session's list is empty, and its key no longer written.
        device_notices::remove(&mut session.device_notices, "silent", "B");
        session.save_to(&path).unwrap();
        assert_eq!(in_file().device_notices, users.device_notices);
        read_after_all(&path);
    }

    #[test]
    fn an_entry_changed_in_one_thing_keeps_the_rest_of_the_users() {
        // A list inside an entry is one value, not two to join.
        let merged_text = merge(
            "list = [{ id = \"X\", v = [1], gone = 1, same = 1 }]",
            "list = [{ id = \"X\", v = [2], same = 1 }]",
            "list = [{ id = \"X\", v = [7, 8], gone = 9, same = 9, later = 5 }]",
            &LIST,
        )
        .unwrap();
        let expected: toml::Table =
            toml::from_str("list = [{ id = \"X\", v = [2], same = 9, later = 5 }]").unwrap();
        assert_eq!(merged_text.parse::<toml::Table>().unwrap(), expected);
    }

    #[test]
    fn the_first_volume_of_a_device_in_a_held_session_leaves_the_users() {
        use crate::{DeviceDirection, Settings, TargetVolume};
        let volume = |target: &str, level: f32| TargetVolume {
            target: target.to_owned(),
            channel_volumes: vec![level, level],
            direction: DeviceDirection::Output,
            ..TargetVolume::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        let users = Settings {
            device_volumes: vec![volume("A", 0.25), volume("B", 0.5)],
            ..Settings::default()
        };
        users.save_to(&path).unwrap();
        let mut session = Settings::unread();
        left_unread(&path, &toml::to_string_pretty(&session).unwrap());
        for target in ["B", "A"] {
            assert!(session.by_itself(&path, |session| {
                session.remember_target_volume(volume(target, 1.0))
            }));
        }
        session.save_to(&path).unwrap();
        let saved = |path: &Path| -> Settings {
            toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        assert_eq!(saved(&path).device_volumes, users.device_volumes);

        // A level the user then sets is kept.
        assert!(session.remember_target_volume(volume("B", 0.75)));
        session.save_to(&path).unwrap();
        assert_eq!(
            saved(&path).device_volumes,
            [volume("A", 0.25), volume("B", 0.75)]
        );
        read_after_all(&path);
    }

    #[test]
    fn sanitise_keeps_the_first_entry_for_a_device() {
        let mut settings: crate::Settings = toml::from_str(
            "[[device_configs]]\ndevice_id = \"X\"\npreset = \"Music\"\n\
             [[device_configs]]\ndevice_id = \"A\"\n\
             [[device_configs]]\ndevice_id = \"X\"\npreset = \"Gaming\"\n\
             [[device_configs]]\ndevice_id = \"X\"\ndirection = \"input\"\n",
        )
        .unwrap();
        settings.sanitise();
        let left: Vec<(&str, &str)> = settings
            .device_configs
            .iter()
            .map(|entry| (entry.device_id.as_str(), entry.preset.as_str()))
            .collect();
        assert_eq!(left, [("X", "Music"), ("A", ""), ("X", "")]);
    }

    #[test]
    fn errors_about_the_file_are_not_a_holder() {
        assert!(!is_held(&io::Error::from(io::ErrorKind::NotFound)));
        assert!(!is_held(&io::Error::from(io::ErrorKind::PermissionDenied)));
        // ERROR_ACCESS_DENIED, and EACCES on Unix.
        assert!(!is_held(&io::Error::from_raw_os_error(5)));
        assert_eq!(is_held(&io::Error::from_raw_os_error(32)), cfg!(windows));
        assert_eq!(is_held(&io::Error::from_raw_os_error(33)), cfg!(windows));
    }

    /// Open `path` as a backup tool or a sync client might: denying others every share but
    /// `share` (`FILE_SHARE_*`).
    #[cfg(windows)]
    fn hold(path: &Path, share: u32) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(path)
            .expect("hold the file")
    }

    /// `FILE_SHARE_DELETE`: the holder lets the file be renamed, but not read.
    #[cfg(windows)]
    const SHARE_DELETE: u32 = 4;

    #[cfg(windows)]
    #[test]
    fn held_settings_are_not_moved_aside_and_keep_the_users_values_and_the_sessions() {
        use crate::Settings;
        for share in [0, SHARE_DELETE] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("settings.toml");
            let mine = b"power = false\n";
            std::fs::write(&path, mine).unwrap();
            assert!(
                Settings::default().power,
                "the file must differ from the defaults"
            );

            let holder = hold(&path, share);
            let mut loaded = Settings::load_from(&path);
            // The defaults of a file that could not be read: A9 is not decided on it (pa4), and
            // its record, the same in the defaults the merge compares with, is not written.
            assert_eq!(loaded, Settings::created(crate::PLATFORM));
            assert!(is_left_unread(&path));
            assert!(
                !Settings::bad_path(&path).exists(),
                "share {share}: moved aside"
            );
            loaded.hide_notifications = !loaded.hide_notifications;
            let err = loaded.save_to(&path).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::ResourceBusy, "share {share}");
            drop(holder);
            assert_eq!(std::fs::read(&path).unwrap(), mine, "share {share}");

            // Let go of, the file takes the session's change and keeps the user's own values.
            loaded.save_to(&path).unwrap();
            let again = Settings::load_from(&path);
            assert!(!again.power, "share {share}: the user's value");
            assert_eq!(
                again.hide_notifications, loaded.hide_notifications,
                "share {share}: the session's change"
            );
            assert!(!is_left_unread(&path));
            again.save_to(&path).unwrap();
            assert!(!Settings::load_from(&path).power);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_held_app_store_is_neither_moved_aside_nor_saved_over_while_held() {
        use crate::{AppKey, AppRules, DeviceDirection};
        let player = AppKey {
            binary: "player.exe".to_owned(),
            ..AppKey::default()
        };
        for share in [0, SHARE_DELETE] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("apps.toml");
            let mut users = AppRules::default();
            users.upsert(&player, DeviceDirection::Output, "Rock", 5);
            users.save_to(&path).unwrap();
            let mine = std::fs::read(&path).unwrap();

            let holder = hold(&path, share);
            let mut loaded = AppRules::load_from(&path);
            assert!(
                !AppRules::bad_path(&path).exists(),
                "share {share}: moved aside"
            );
            assert!(loaded.seen(&player, 5), "the session does not know it");
            assert!(
                loaded.save_to(&path).is_err(),
                "share {share}: saved while held"
            );
            drop(holder);
            assert_eq!(std::fs::read(&path).unwrap(), mine, "share {share}");
            loaded.save_to(&path).unwrap();
            assert_eq!(AppRules::load_from(&path), users, "share {share}");
        }
    }
}
