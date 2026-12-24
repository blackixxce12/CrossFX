//! The list of headphone profiles (AGENTS.md 3.13, design R-3): fetched, kept and read.
//!
//! The list is OPRA's (<https://github.com/opra-project/OPRA>), an open community project; its data
//! is under CC BY-SA 4.0. CrossFX carries none of it: the user's computer fetches it from the
//! address the project gives for open programs.
//!
//! * **Only at the press of a button.** [`Ask::Download`] is the one thing here that uses the
//!   network, and only the page's own buttons ask for it. Nothing is fetched when the page opens,
//!   by the clock, or again after a failure.
//! * **The request says nothing about the headphones.** The whole list is one file, the same for
//!   everybody, so the search happens here and the server never learns what was looked for.
//! * **The answer is not trusted.** Its size is held to a limit, it is read by
//!   `crossfx_core::opra`, and only a list that passes takes the place of the one that is kept: an
//!   error, a login page or half a file leaves that one as it was.
//!
//! The list is kept in [`Settings::local_dir`]'s `headphones`, as it came, beside a small file with
//! its ETag and its date; it is read when the page opens and let go with the window. The network,
//! the disk and the reading are on a thread of their own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, TryRecvError};
use crossfx_core::{Settings, atomic, opra};
use serde::{Deserialize, Serialize};

use crate::updates::{Failure, Request, Server, Transport, is_etag, unix_now};
use crate::wake::Waker;

/// The project's page, which the window links to: the only address of the project's that is ever
/// opened, whatever the list holds.
pub const REPOSITORY: &str = "https://github.com/opra-project/OPRA";
/// The list's place on [`Server::Opra`]. The form it has is in its name.
const PATH: &str = "database_v1.jsonl";
/// The most time one download takes.
const TIME_LIMIT: Duration = Duration::from_secs(60);

const FOLDER: &str = "headphones";
const LIST_FILE: &str = "opra_v1.jsonl";
const KEPT_FILE: &str = "opra.toml";

/// Where the list is kept; `None` where the system names no such folder.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    Settings::local_dir().map(|dir| dir.join(FOLDER))
}

/// What is asked of the [`Shelf`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Read the list that is kept, if there is one. No network.
    Load,
    /// Fetch the list, or a newer one: a button was pressed.
    Download,
    /// Delete the list that is kept.
    Delete,
}

/// What is being done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Reading,
    Downloading,
}

/// Why the last thing asked came to nothing, or not to all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Linux: there is no curl program to download with.
    NoCurl,
    /// No whole answer, or not the list's.
    NotDownloaded,
    /// The answer is not a list that can be used.
    Damaged,
    /// The list that was kept cannot be read.
    SavedUnreadable,
    /// The new list is here, but could not be written down.
    NotSaved,
    NotDeleted,
}

/// What is kept beside the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    /// When the server last gave the list, or said that it is still the newest (seconds since
    /// 1970).
    #[serde(skip_serializing_if = "Option::is_none")]
    fetched: Option<i64>,
    /// The list's length: this file says nothing about a list of another one.
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
}

/// The list in memory.
#[derive(Clone)]
pub struct List {
    pub catalogue: Arc<opra::Catalogue>,
    kept: Kept,
}

impl List {
    /// The day the list is of, as `2026-12-24` in the computer's time zone, if it is known.
    #[must_use]
    pub fn date(&self) -> Option<String> {
        let time = jiff::Timestamp::from_second(self.kept.fetched?).ok()?;
        let zone = jiff::tz::TimeZone::system();
        Some(time.to_zoned_datetime(zone).date().to_string())
    }

    #[cfg(test)]
    pub(crate) fn of(catalogue: opra::Catalogue, fetched: i64) -> Self {
        Self {
            catalogue: Arc::new(catalogue),
            kept: Kept {
                fetched: Some(fetched),
                ..Kept::default()
            },
        }
    }
}

/// Its size, not its thousands of models.
impl std::fmt::Debug for List {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("List")
            .field("models", &self.catalogue.len())
            .field("kept", &self.kept)
            .finish()
    }
}

/// What the window is to know.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub list: Option<List>,
    pub busy: Option<Busy>,
    pub problem: Option<Problem>,
}

/// What a job brought: the list, if there is one now, and what went wrong.
type Outcome = (Option<List>, Option<Problem>);

/// The list, where it is kept, and the one job at a time that is done with it.
pub struct Shelf {
    transport: Arc<dyn Transport>,
    folder: Option<PathBuf>,
    waker: Waker,
    state: State,
    job: Option<Receiver<Outcome>>,
}

impl Shelf {
    /// A list kept in `folder` and fetched through `transport`. Nothing is read yet.
    #[must_use]
    pub fn new(transport: Arc<dyn Transport>, folder: Option<PathBuf>, waker: &Waker) -> Self {
        Self {
            transport,
            folder,
            waker: waker.clone(),
            state: State::default(),
            job: None,
        }
    }

    #[must_use]
    pub const fn state(&self) -> &State {
        &self.state
    }

    /// Do what is asked, unless something is being done.
    pub fn ask(&mut self, ask: Ask) {
        if self.job.is_some() {
            return;
        }
        match ask {
            Ask::Load => {
                // What is in memory is what is kept, or newer.
                if self.state.list.is_none() {
                    self.state.problem = None;
                    self.load();
                }
            }
            Ask::Download => {
                self.state.problem = None;
                let transport = Arc::clone(&self.transport);
                let folder = self.folder.clone();
                let held = self.state.list.clone();
                self.start(Busy::Downloading, move || {
                    download(&*transport, folder.as_deref(), held, unix_now())
                });
            }
            Ask::Delete => {
                self.state.problem = None;
                match self.folder.as_deref().map_or(Ok(()), delete) {
                    Ok(()) => self.state.list = None,
                    Err(err) => {
                        log::warn!("could not delete the headphone list: {err}");
                        self.state.problem = Some(Problem::NotDeleted);
                    }
                }
            }
        }
    }

    fn load(&mut self) {
        if let Some(folder) = self.folder.clone() {
            self.start(Busy::Reading, move || match load(&folder) {
                Ok(list) => (list, None),
                Err(why) => {
                    log::warn!("the saved headphone list cannot be read: {why}");
                    (None, Some(Problem::SavedUnreadable))
                }
            });
        }
    }

    fn start(&mut self, busy: Busy, job: impl FnOnce() -> Outcome + Send + 'static) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let waker = self.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("crossfx-headphones".to_owned())
            .spawn(move || {
                if tx.send(job()).is_ok() {
                    waker.wake();
                }
            });
        match spawned {
            Ok(_) => {
                self.job = Some(rx);
                self.state.busy = Some(busy);
            }
            Err(err) => {
                log::warn!("no thread for the headphone list: {err}");
                self.state.problem = Some(failed(busy));
            }
        }
    }

    /// Take in what a job brought, on every poll; whether the state changed. `open`: the window
    /// that shows it is open. Without it nothing is held: a download that ends by then is on the
    /// disk.
    pub fn poll(&mut self, open: bool) -> bool {
        let mut changed = false;
        if let (Some(job), Some(busy)) = (&self.job, self.state.busy) {
            let outcome = match job.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some((None, Some(failed(busy)))),
            };
            if let Some((list, problem)) = outcome {
                self.job = None;
                self.state.busy = None;
                // A list read after a failed download does not unsay the failure; reading that was
                // asked for began by clearing it.
                if problem.is_some() || busy == Busy::Downloading {
                    self.state.problem = problem;
                }
                changed = true;
                if list.is_some() {
                    self.state.list = list;
                } else if busy == Busy::Downloading && self.state.list.is_none() && open {
                    // The window was closed and opened again meanwhile: the list that is kept has
                    // not been read yet. What went wrong stays said.
                    self.load();
                }
            }
        }
        if !open && self.job.is_none() {
            self.state = State::default();
        }
        changed
    }
}

/// What is said when the thread that did `busy` ended without a word, or could not begin.
const fn failed(busy: Busy) -> Problem {
    match busy {
        Busy::Reading => Problem::SavedUnreadable,
        Busy::Downloading => Problem::NotDownloaded,
    }
}

/// The list kept in `folder`; `None` when there is none.
fn load(folder: &Path) -> Result<Option<List>, String> {
    use std::io::Read as _;
    let file = match std::fs::File::open(folder.join(LIST_FILE)) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(opra::SIZE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let catalogue = opra::Catalogue::read(&bytes).map_err(|why| format!("{why:?}"))?;
    let kept = std::fs::read_to_string(folder.join(KEPT_FILE))
        .ok()
        .and_then(|text| toml::from_str::<Kept>(&text).ok())
        .filter(|kept| kept.bytes == Some(bytes.len() as u64))
        .unwrap_or_default();
    Ok(Some(List {
        catalogue: Arc::new(catalogue),
        kept,
    }))
}

/// Whether the list `kept` speaks of is in `folder` still: what a `304` can stand for.
fn is_there(folder: Option<&Path>, kept: &Kept) -> bool {
    let length = folder
        .and_then(|folder| std::fs::metadata(folder.join(LIST_FILE)).ok())
        .map(|file| file.len());
    length.is_some() && length == kept.bytes
}

/// Fetch the list, `held` being the one in memory, and write it down.
fn download(
    transport: &dyn Transport,
    folder: Option<&Path>,
    held: Option<List>,
    now: i64,
) -> Outcome {
    let etag = held
        .as_ref()
        .filter(|list| is_there(folder, &list.kept))
        .and_then(|list| list.kept.etag.clone())
        .filter(|etag| is_etag(etag));
    let request = Request {
        server: Server::Opra,
        path: PATH,
        accept: "Accept: */*",
        etag: etag.as_deref(),
        within: TIME_LIMIT,
        limit: opra::SIZE_LIMIT,
        gzip: true,
    };
    let answer = match transport.get(&request) {
        Ok(answer) => answer,
        Err(Failure::NoCurl) => return (held, Some(Problem::NoCurl)),
        Err(Failure::Other(why)) => {
            log::info!("the headphone list was not downloaded: {why}");
            return (held, Some(Problem::NotDownloaded));
        }
    };
    match (answer.status, held) {
        (304, Some(mut list)) if etag.is_some() => {
            list.kept.fetched = Some(now);
            // Its date is not worth a word to the user when it cannot be written down.
            if let Some(Err(err)) = folder.map(|folder| save_kept(folder, &list.kept)) {
                log::warn!("could not keep the headphone list's date: {err}");
            }
            (Some(list), None)
        }
        (200, held) => match opra::Catalogue::read(&answer.body) {
            Ok(catalogue) => {
                let mut list = List {
                    catalogue: Arc::new(catalogue),
                    kept: Kept {
                        etag: answer.etag.filter(|etag| is_etag(etag)),
                        fetched: Some(now),
                        bytes: Some(answer.body.len() as u64),
                    },
                };
                let saved = folder
                    .ok_or_else(|| std::io::Error::other("no folder to keep it in"))
                    .and_then(|folder| {
                        // The list first: its companion's length tells whether it is of this one.
                        atomic::write(&folder.join(LIST_FILE), &answer.body)?;
                        save_kept(folder, &list.kept)
                    });
                let problem = saved.err().map(|err| {
                    log::warn!("could not keep the headphone list: {err}");
                    list.kept.bytes = None;
                    Problem::NotSaved
                });
                (Some(list), problem)
            }
            Err(why) => {
                log::warn!("the downloaded headphone list is not used: {why:?}");
                (held, Some(Problem::Damaged))
            }
        },
        // A redirect too: the list has one address, and is asked for nowhere else.
        (status, held) => {
            log::info!("the headphone list was not downloaded: status {status}");
            (held, Some(Problem::NotDownloaded))
        }
    }
}

fn save_kept(folder: &Path, kept: &Kept) -> std::io::Result<()> {
    let text = toml::to_string(kept).map_err(std::io::Error::other)?;
    atomic::write(&folder.join(KEPT_FILE), text.as_bytes())
}

/// Delete the list kept in `folder`, and the folder when nothing else is in it.
fn delete(folder: &Path) -> std::io::Result<()> {
    for file in [LIST_FILE, KEPT_FILE] {
        match std::fs::remove_file(folder.join(file)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    let _ = std::fs::remove_dir(folder);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::updates::Answer;
    use crate::updates::tests::Fake;
    use std::time::Instant;

    const URL: &str = "https://opra.roonlabs.net/database_v1.jsonl";

    /// A list as the server would send it, all of it made up: `brand`'s `models` models, One to
    /// the last, each with a profile by Somebody and the first with a second one that would lower
    /// the sound too much.
    pub(crate) fn made_up(brand: &str, models: usize) -> Vec<u8> {
        let eq = |id: &str, product: &str, author: &str, gain: f64| {
            serde_json::json!({"type": "eq", "id": id, "data": {
                "product_id": product, "author": author,
                "details": "Measured by Someone Else • Made-up target",
                "type": "parametric_eq",
                "parameters": {"gain_db": -4.0, "bands": [
                    {"type": "low_shelf", "frequency": 100, "gain_db": gain, "q": 0.7},
                    {"type": "peak_dip", "frequency": 3000, "gain_db": -2.5, "q": 1.5},
                ]},
            }})
        };
        let mut lines = vec![
            serde_json::json!({"type": "vendor", "id": "brand", "data": {"name": brand}})
                .to_string(),
        ];
        for index in 0..models {
            let id = format!("brand_{index}");
            lines.push(
                serde_json::json!({"type": "product", "id": id, "data": {
                    "vendor_id": "brand", "name": format!("Model {index:04}"),
                    "type": "headphones", "subtype": "in_ear",
                }})
                .to_string(),
            );
            lines.push(eq(&format!("{id}_eq"), &id, "Somebody", 4.0).to_string());
        }
        lines.push(eq("loud", "brand_0", "Too Loud", 20.0).to_string());
        lines.join("\n").into_bytes()
    }

    fn list_answer(brand: &str, etag: &str) -> Answer {
        Answer {
            status: 200,
            etag: Some(etag.to_owned()),
            body: made_up(brand, 1000),
            ..Answer::default()
        }
    }

    fn status(status: u16) -> Answer {
        Answer {
            status,
            ..Answer::default()
        }
    }

    fn shelf(fake: &Arc<Fake>, folder: &Path) -> Shelf {
        let transport: Arc<dyn Transport> = Arc::clone(fake) as _;
        Shelf::new(transport, Some(folder.to_path_buf()), &Waker::new())
    }

    /// Wait for the jobs to end, as the polls would.
    pub(crate) fn settle(shelf: &mut Shelf) {
        let until = Instant::now() + Duration::from_secs(60);
        while shelf.state().busy.is_some() {
            assert!(Instant::now() < until, "the job does not end");
            shelf.poll(true);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn brand(shelf: &Shelf) -> Option<&str> {
        let list = shelf.state().list.as_ref()?;
        Some(list.catalogue.model(0)?.vendor.as_str())
    }

    #[test]
    fn nothing_is_asked_of_the_network_until_the_download_is_and_it_is_asked_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join(FOLDER);
        let fake = Arc::new(Fake::new([Ok(list_answer("Acme", "\"a\""))]));
        let mut shelf = shelf(&fake, &folder);
        shelf.ask(Ask::Load);
        settle(&mut shelf);
        shelf.ask(Ask::Delete);
        shelf.poll(false);
        shelf.ask(Ask::Load);
        settle(&mut shelf);
        assert!(shelf.state().list.is_none() && shelf.state().problem.is_none());
        assert!(fake.asked().is_empty());
        assert!(!folder.exists(), "looking makes nothing");

        shelf.ask(Ask::Download);
        assert_eq!(shelf.state().busy, Some(Busy::Downloading));
        // Pressed again while it runs.
        shelf.ask(Ask::Download);
        shelf.ask(Ask::Delete);
        settle(&mut shelf);
        assert_eq!(brand(&shelf), Some("Acme"));
        assert_eq!(shelf.state().problem, None);
        assert_eq!(fake.asked(), [(URL.to_owned(), None)]);
        assert_eq!(
            std::fs::read(folder.join(LIST_FILE)).unwrap(),
            made_up("Acme", 1000),
            "kept as it came"
        );
    }

    #[test]
    fn a_kept_list_is_read_without_the_network_and_asked_about_by_its_etag() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = Arc::new(Fake::new([Ok(list_answer("Acme", "W/\"a\""))]));
        let mut before = shelf(&first, dir.path());
        before.ask(Ask::Download);
        settle(&mut before);

        let fake = Arc::new(Fake::new([
            Ok(status(304)),
            Ok(list_answer("Newer", "\"b\"")),
            Ok(status(304)),
        ]));
        let mut shelf = shelf(&fake, dir.path());
        shelf.ask(Ask::Load);
        assert_eq!(shelf.state().busy, Some(Busy::Reading));
        settle(&mut shelf);
        assert_eq!(brand(&shelf), Some("Acme"));
        assert!(shelf.state().list.as_ref().unwrap().date().is_some());
        assert!(fake.asked().is_empty());
        for expected in ["Acme", "Newer"] {
            shelf.ask(Ask::Download);
            settle(&mut shelf);
            assert_eq!(brand(&shelf), Some(expected));
            assert_eq!(shelf.state().problem, None);
        }
        // The file is gone: a 304 would stand for nothing, so none is invited.
        std::fs::remove_file(dir.path().join(LIST_FILE)).unwrap();
        shelf.ask(Ask::Download);
        settle(&mut shelf);
        assert_eq!(shelf.state().problem, Some(Problem::NotDownloaded));
        assert_eq!(brand(&shelf), Some("Newer"), "what is in memory stays");
        let etags: Vec<Option<String>> = fake.asked().into_iter().map(|(_, etag)| etag).collect();
        assert_eq!(
            etags,
            [Some("W/\"a\"".to_owned()), Some("W/\"a\"".to_owned()), None]
        );
    }

    #[test]
    fn a_304_moves_the_date_and_nothing_else() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fake = Fake::new([Ok(list_answer("Acme", "\"a\"")), Ok(status(304))]);
        let (list, problem) = download(&fake, Some(dir.path()), None, 1_800_000_000);
        assert_eq!(problem, None);
        let (list, problem) = download(&fake, Some(dir.path()), list, 1_900_000_000);
        assert_eq!(problem, None);
        let list = list.unwrap();
        assert_eq!(list.kept.fetched, Some(1_900_000_000));
        let again = load(dir.path()).unwrap().unwrap();
        assert_eq!(again.kept, list.kept);
        assert_eq!(again.catalogue, list.catalogue);
        assert_eq!(again.date(), list.date());
        // A date that is none is not shown.
        for fetched in [None, Some(i64::MAX), Some(i64::MIN)] {
            let mut odd = list.clone();
            odd.kept.fetched = fetched;
            assert_eq!(odd.date(), None);
        }
    }

    #[test]
    fn an_answer_that_is_no_list_leaves_the_kept_one_as_it_was() {
        let dir = tempfile::tempdir().expect("tempdir");
        let good = made_up("Acme", 1000);
        let fake = Fake::new([Ok(list_answer("Acme", "\"a\""))]);
        let (held, _) = download(&fake, Some(dir.path()), None, 5);
        let files = || {
            (
                std::fs::read(dir.path().join(LIST_FILE)).unwrap(),
                std::fs::read(dir.path().join(KEPT_FILE)).unwrap(),
            )
        };
        let before = files();
        let with = |body: Vec<u8>| Answer {
            status: 200,
            etag: Some("\"new\"".to_owned()),
            body,
            ..Answer::default()
        };
        let moved = Answer {
            status: 302,
            location: Some(URL.to_owned()),
            ..Answer::default()
        };
        for (answer, expected) in [
            (Ok(with(Vec::new())), Problem::Damaged),
            (Ok(with(good[..good.len() / 2].to_vec())), Problem::Damaged),
            (Ok(with(good[..good.len() - 1].to_vec())), Problem::Damaged),
            (Ok(with(b"<html>Log in</html>".to_vec())), Problem::Damaged),
            (Ok(with(made_up("Few", 900))), Problem::Damaged),
            (Ok(with(vec![b' '; opra::SIZE_LIMIT + 1])), Problem::Damaged),
            (Ok(moved), Problem::NotDownloaded),
            (Ok(status(0)), Problem::NotDownloaded),
            (Ok(status(403)), Problem::NotDownloaded),
            (Ok(status(500)), Problem::NotDownloaded),
            (
                Err(Failure::other("the answer is too large")),
                Problem::NotDownloaded,
            ),
            (Err(Failure::NoCurl), Problem::NoCurl),
        ] {
            let fake = Fake::new([answer]);
            let (list, problem) = download(&fake, Some(dir.path()), held.clone(), 9);
            assert_eq!(problem, Some(expected));
            assert_eq!(list.unwrap().kept, held.as_ref().unwrap().kept);
            assert_eq!(files(), before, "{expected:?}");
            assert_eq!(fake.asked().len(), 1, "a redirect is not followed");
        }
        // A 304 nobody asked for says nothing.
        let (list, problem) = download(&Fake::new([Ok(status(304))]), Some(dir.path()), None, 9);
        assert!(list.is_none());
        assert_eq!(problem, Some(Problem::NotDownloaded));
    }

    #[test]
    fn a_failed_download_with_nothing_read_yet_reads_the_kept_list_and_still_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(LIST_FILE), made_up("Acme", 1000)).unwrap();
        let fake = Arc::new(Fake::new([Ok(status(500))]));
        let mut shelf = shelf(&fake, dir.path());
        shelf.ask(Ask::Download);
        settle(&mut shelf);
        assert_eq!(brand(&shelf), Some("Acme"));
        assert_eq!(shelf.state().problem, Some(Problem::NotDownloaded));
        // Without its companion the list has no date and no ETag.
        assert_eq!(shelf.state().list.as_ref().unwrap().date(), None);
    }

    #[test]
    fn a_kept_list_that_was_damaged_is_said_to_be_and_a_companion_of_another_is_not_believed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fake = Arc::new(Fake::new([Ok(list_answer("Acme", "\"a\""))]));
        let mut shelf = shelf(&fake, dir.path());
        std::fs::write(dir.path().join(LIST_FILE), "{\"type\":").unwrap();
        shelf.ask(Ask::Load);
        settle(&mut shelf);
        assert_eq!(shelf.state().problem, Some(Problem::SavedUnreadable));
        shelf.ask(Ask::Download);
        settle(&mut shelf);
        assert_eq!(shelf.state().problem, None);
        std::fs::write(dir.path().join(LIST_FILE), made_up("Other", 1001)).unwrap();
        let other = load(dir.path()).unwrap().unwrap();
        assert_eq!(other.kept, Kept::default());
        for broken in ["", "etag = 5", "\u{0}"] {
            std::fs::write(dir.path().join(KEPT_FILE), broken).unwrap();
            assert_eq!(load(dir.path()).unwrap().unwrap().kept, Kept::default());
        }
    }

    #[test]
    fn a_list_that_cannot_be_written_is_used_and_said_to_be_lost_with_the_window() {
        let dir = tempfile::tempdir().expect("tempdir");
        // A file stands where the folder should be.
        let folder = dir.path().join(FOLDER);
        std::fs::write(&folder, "in the way").unwrap();
        for folder in [Some(folder.as_path()), None] {
            let fake = Fake::new([Ok(list_answer("Acme", "\"a\"")), Ok(status(500))]);
            let (list, problem) = download(&fake, folder, None, 5);
            assert_eq!(problem, Some(Problem::NotSaved));
            assert!(list.is_some());
            let _ = download(&fake, folder, list, 6);
            assert_eq!(fake.asked()[1].1, None, "nothing kept, nothing to compare");
        }
    }

    #[test]
    fn deleting_takes_both_files_and_the_window_closed_lets_the_list_go() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join(FOLDER);
        let fake = Arc::new(Fake::new([
            Ok(list_answer("Acme", "\"a\"")),
            Ok(list_answer("Newer", "\"b\"")),
        ]));
        let mut shelf = shelf(&fake, &folder);
        shelf.ask(Ask::Download);
        settle(&mut shelf);
        shelf.poll(false);
        assert!(shelf.state().list.is_none());
        assert!(folder.join(LIST_FILE).exists());
        shelf.ask(Ask::Load);
        settle(&mut shelf);
        assert_eq!(brand(&shelf), Some("Acme"));
        shelf.ask(Ask::Delete);
        assert!(shelf.state().list.is_none() && shelf.state().problem.is_none());
        assert!(!folder.exists());
        // A download the window did not wait for is on the disk all the same.
        shelf.ask(Ask::Download);
        let until = Instant::now() + Duration::from_secs(60);
        while shelf.state().busy.is_some() {
            assert!(Instant::now() < until);
            shelf.poll(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(shelf.state().list.is_none());
        assert!(folder.join(LIST_FILE).exists() && folder.join(KEPT_FILE).exists());
        assert_eq!(
            load(&folder).unwrap().unwrap().kept.etag.as_deref(),
            Some("\"b\"")
        );
    }
}
