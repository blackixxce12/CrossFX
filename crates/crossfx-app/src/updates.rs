//! The update check: is there a newer CrossFX on GitHub?
//!
//! Only with the user's consent (`Settings::update_check`) or at the press of "Check now". One GET
//! of [`LATEST`], which says nothing about the user or the computer: the User-Agent is `CrossFX`,
//! without a version, and there are no cookies and no credentials. At most one automatic request
//! in [`DAY`], across restarts, whatever came of it. Nothing is downloaded: the notice's button
//! opens the release's page, whose address is built here from a tag that passed
//! [`Release::from_tag`], never taken from the answer.
//!
//! What is here decides; the system asks: WinHTTP on Windows (`crate::win::http`), the curl program
//! on Linux (`Curl`), both behind [`Transport`]. `crate::app` has the switch, the question, the
//! lines in Settings and the notice.
//!
//! [`Transport`] serves one more request, the list of headphone profiles (`crate::catalogue`), which
//! is made at the press of its button alone. [`Server`] names all the servers there are.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Where the newest release is asked for.
pub const LATEST: &str = "https://api.github.com/repos/blackixxce12/CrossFX/releases/latest";
/// The one host the update check asks, with its scheme: a redirect anywhere else is not followed.
pub const ORIGIN: &str = Server::GitHub.origin();
/// Where a release's page is, before its tag.
const RELEASE_PAGE: &str = "https://github.com/blackixxce12/CrossFX/releases/tag/";
/// What the request names itself.
pub const USER_AGENT: &str = "CrossFX";
/// The form of the answer asked for: GitHub's JSON.
pub const ACCEPT: &str = "Accept: application/vnd.github+json";

/// The least time between two automatic requests, in seconds.
pub const DAY: i64 = 24 * 60 * 60;
/// No automatic request sooner than this after the start.
pub const AFTER_START: Duration = Duration::from_secs(60);
/// The most time one check takes, its redirects included.
pub const TIME_LIMIT: Duration = Duration::from_secs(15);
/// The largest answer that is read.
pub const SIZE_LIMIT: usize = 1024 * 1024;
/// Redirects followed in one check (GitHub answers with one after a repository is renamed).
const REDIRECTS: usize = 2;

/// The file in `Settings::local_dir()` that keeps [`Kept`].
const FILE_NAME: &str = "update-check.toml";

/// Where [`Kept`] is kept; `None` where the system names no such folder.
#[must_use]
pub fn file() -> Option<PathBuf> {
    crossfx_core::Settings::local_dir().map(|dir| dir.join(FILE_NAME))
}

/// Now, in seconds since 1970.
#[must_use]
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------------------------

/// A stable release: a tag that is `v`, three numbers and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    tag: String,
    number: [u32; 3],
}

impl Release {
    /// The release `tag` names: `^v[0-9]+\.[0-9]+\.[0-9]+$`, each number one that fits.
    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        // Three numbers of ten digits, the dots and the `v`.
        if tag.len() > 33 {
            return None;
        }
        let number = numbers(tag.strip_prefix('v')?)?;
        Some(Self {
            tag: tag.to_owned(),
            number,
        })
    }

    /// The tag itself.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The version, as the notice says it: `1.1.2`.
    #[must_use]
    pub fn version(&self) -> String {
        let [major, minor, patch] = self.number;
        format!("{major}.{minor}.{patch}")
    }

    /// The release's page.
    #[must_use]
    pub fn page(&self) -> String {
        format!("{RELEASE_PAGE}{}", self.tag)
    }

    /// Whether this is newer than `running`, a version such as `1.1.1` or `1.1.1-rc.1`: a release
    /// candidate is older than the release of its number. Nothing is newer than a version that
    /// cannot be read.
    #[must_use]
    pub fn newer_than(&self, running: &str) -> bool {
        let running = running.split('+').next().unwrap_or_default();
        let (core, candidate) = running
            .split_once('-')
            .map_or((running, false), |(core, _)| (core, true));
        numbers(core).is_some_and(|core| self.number > core || (candidate && self.number == core))
    }
}

/// `1.2.3`, digits only.
fn numbers(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.').map(|part| {
        (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    });
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

// ---------------------------------------------------------------------------------------------
// What is kept between two checks
// ---------------------------------------------------------------------------------------------

/// What a check leaves for the next one, and for the next start: never in `settings.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// When GitHub was last asked, whatever came of it (seconds since 1970).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tried: Option<i64>,
    /// When it last answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
    /// The answer's ETag, for the next request's `If-None-Match`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// The newest release's tag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// The tag the user was last told of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told: Option<String>,
}

impl Kept {
    /// What `path` keeps; nothing where it is missing or cannot be read.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Write it to `path`.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        crossfx_core::atomic::write(path, text.as_bytes())
    }

    /// The release newer than `running`, if the last answer named one.
    #[must_use]
    pub fn newer(&self, running: &str) -> Option<Release> {
        self.latest
            .as_deref()
            .and_then(Release::from_tag)
            .filter(|release| release.newer_than(running))
    }

    /// [`Kept::newer`], while the user has not been told of that version.
    #[must_use]
    pub fn untold(&self, running: &str) -> Option<Release> {
        let told = self.told.as_deref().and_then(Release::from_tag);
        self.newer(running)
            .filter(|release| told.is_none_or(|told| told.number != release.number))
    }

    /// The ETag to send: one that is an ETag, kept with a release a `304` can stand for.
    fn condition(&self) -> Option<&str> {
        self.latest.as_deref().and_then(Release::from_tag)?;
        self.etag.as_deref().filter(|etag| is_etag(etag))
    }
}

/// Whether `text` is an ETag that can go into a header as it is: `"…"` or `W/"…"`, printable ASCII
/// with no quote inside.
pub(crate) fn is_etag(text: &str) -> bool {
    text.len() <= 256
        && text
            .strip_prefix("W/")
            .unwrap_or(text)
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .is_some_and(|inside| inside.bytes().all(|b| b.is_ascii_graphic() && b != b'"'))
}

/// Whether an automatic request is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Now,
    Later,
    /// The last request lies in the future: the clock was set back. It counts as made now, so
    /// that a day of waiting begins, and neither a request too soon nor years of none follow.
    ClockWentBack,
}

/// Whether a request is due at `now`, the last one made at `tried`.
#[must_use]
pub fn due(tried: Option<i64>, now: i64) -> Due {
    match tried {
        None => Due::Now,
        Some(tried) if tried > now => Due::ClockWentBack,
        Some(tried) if now.saturating_sub(tried) >= DAY => Due::Now,
        Some(_) => Due::Later,
    }
}

// ---------------------------------------------------------------------------------------------
// One check
// ---------------------------------------------------------------------------------------------

/// Why a check came to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Linux: there is no curl program to ask with.
    NoCurl,
    /// Anything else, as a line for the log.
    Other(String),
}

impl Failure {
    pub(crate) fn other(why: impl Into<String>) -> Self {
        Self::Other(why.into())
    }
}

/// An HTTP answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub etag: Option<String>,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// The servers CrossFX asks, all of them: a request names one, and no address from an answer or a
/// file ever becomes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Server {
    /// The update check's.
    GitHub,
    /// The list of headphone profiles' (`crate::catalogue`).
    Opra,
}

impl Server {
    /// Its address: HTTPS, the host and the slash after it.
    #[must_use]
    pub const fn origin(self) -> &'static str {
        match self {
            Self::GitHub => "https://api.github.com/",
            Self::Opra => "https://opra.roonlabs.net/",
        }
    }

    /// Its host.
    #[must_use]
    pub const fn host(self) -> &'static str {
        match self {
            Self::GitHub => "api.github.com",
            Self::Opra => "opra.roonlabs.net",
        }
    }
}

/// One GET.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    pub server: Server,
    /// What follows [`Server::origin`], without a slash before it.
    pub path: &'a str,
    /// The `Accept` header, its name included.
    pub accept: &'static str,
    /// The `If-None-Match` header's value.
    pub etag: Option<&'a str>,
    /// The most time it takes.
    pub within: Duration,
    /// The largest body that is read, in bytes, after it was unpacked.
    pub limit: usize,
    /// The body may come packed; the transport unpacks it.
    pub gzip: bool,
}

impl<'a> Request<'a> {
    /// The update check's, for `url`, which begins with [`ORIGIN`].
    fn for_updates(url: &'a str, etag: Option<&'a str>, within: Duration) -> Option<Self> {
        Some(Self {
            server: Server::GitHub,
            path: url.strip_prefix(ORIGIN)?,
            accept: ACCEPT,
            etag,
            within,
            limit: SIZE_LIMIT,
            gzip: false,
        })
    }

    /// The whole address.
    #[must_use]
    pub fn url(&self) -> String {
        format!("{}{}", self.server.origin(), self.path)
    }
}

/// What asks a [`Server`]. It follows no redirect itself, sends no cookies and no credentials, and
/// reads no more of an answer than the request's limit.
pub trait Transport: Send + Sync {
    /// Make `request`.
    ///
    /// # Errors
    /// No whole answer came within the time and the size.
    fn get(&self, request: &Request<'_>) -> Result<Answer, Failure>;
}

/// Whether `url` is one a redirect may lead to: the same host over HTTPS, in plain characters.
fn may_follow(url: &str) -> bool {
    url.len() <= 512
        && url.strip_prefix(ORIGIN).is_some_and(|path| {
            path.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~/?=&%".contains(&b))
        })
}

/// What GitHub says of a release, as far as it is read.
#[derive(Deserialize)]
struct Said {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

/// What `answer` leaves of `kept`, which it was asked with (`conditional`: with its ETag). A
/// release that is a draft, a prerelease or not a plain version is no answer.
fn take(answer: &Answer, kept: &Kept, conditional: bool, now: i64) -> Result<Kept, Failure> {
    match answer.status {
        304 if conditional => Ok(Kept {
            checked: Some(now),
            ..kept.clone()
        }),
        200 => {
            if answer.body.len() > SIZE_LIMIT {
                return Err(Failure::other("the answer is too large"));
            }
            let said: Said = serde_json::from_slice(&answer.body)
                .map_err(|_| Failure::other("the answer is not a release"))?;
            if said.draft || said.prerelease || Release::from_tag(&said.tag_name).is_none() {
                return Err(Failure::other("the answer is not a stable release"));
            }
            Ok(Kept {
                checked: Some(now),
                etag: answer.etag.clone().filter(|etag| is_etag(etag)),
                latest: Some(said.tag_name),
                ..kept.clone()
            })
        }
        403 | 429 => Err(Failure::other(format!(
            "GitHub refused for now (status {})",
            answer.status
        ))),
        status => Err(Failure::other(format!("status {status}"))),
    }
}

/// Ask `transport` once, and what that leaves of `kept`.
///
/// # Errors
/// No answer, or none that can be used: `kept` stands.
pub fn check(transport: &dyn Transport, kept: &Kept, now: i64) -> Result<Kept, Failure> {
    let until = Instant::now() + TIME_LIMIT;
    let etag = kept.condition();
    let mut url = LATEST.to_owned();
    for _ in 0..=REDIRECTS {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::other("no answer in time"));
        }
        let request = Request::for_updates(&url, etag, left)
            .ok_or_else(|| Failure::other("not an address of api.github.com"))?;
        let answer = transport.get(&request)?;
        if !matches!(answer.status, 301 | 302 | 307 | 308) {
            return take(&answer, kept, etag.is_some(), now);
        }
        url = answer
            .location
            .filter(|url| may_follow(url))
            .ok_or_else(|| Failure::other("redirected elsewhere"))?;
    }
    Err(Failure::other("redirected too often"))
}

// ---------------------------------------------------------------------------------------------
// curl
// ---------------------------------------------------------------------------------------------

/// The curl program, started directly, never through a shell, and without the user's `.curlrc`.
#[cfg(any(target_os = "linux", test))]
pub struct Curl {
    program: PathBuf,
}

#[cfg(any(target_os = "linux", test))]
impl Default for Curl {
    fn default() -> Self {
        Self {
            program: PathBuf::from("curl"),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl Curl {
    /// Its arguments. `--disable` has to be the first; a proxy's own headers stay out of the
    /// output, which begins with the answer's.
    fn arguments(request: &Request<'_>) -> Vec<String> {
        let mut arguments: Vec<String> = [
            "--disable",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--include",
            "--suppress-connect-headers",
            "--user-agent",
            USER_AGENT,
            "--header",
            request.accept,
            "--max-filesize",
        ]
        .map(str::to_owned)
        .to_vec();
        arguments.push(request.limit.to_string());
        arguments.push("--max-time".to_owned());
        arguments.push(request.within.as_secs().max(1).to_string());
        if request.gzip {
            arguments.push("--compressed".to_owned());
        }
        if let Some(etag) = request.etag {
            arguments.push("--header".to_owned());
            arguments.push(format!("If-None-Match: {etag}"));
        }
        arguments.push("--url".to_owned());
        arguments.push(request.url());
        arguments
    }

    /// The answer in curl's output: its header block, past those of interim (1xx) answers, and
    /// the body.
    fn answer(mut output: &[u8]) -> Option<Answer> {
        loop {
            let end = output.windows(4).position(|four| four == b"\r\n\r\n")?;
            let head = std::str::from_utf8(&output[..end]).ok()?;
            output = &output[end + 4..];
            let mut lines = head.split("\r\n");
            let mut status = lines.next()?.split(' ');
            if !status.next()?.starts_with("HTTP/") {
                return None;
            }
            let status: u16 = status.next()?.parse().ok()?;
            if (100..200).contains(&status) {
                continue;
            }
            let mut answer = Answer {
                status,
                body: output.to_vec(),
                ..Answer::default()
            };
            for (name, value) in lines.filter_map(|line| line.split_once(':')) {
                let value = Some(value.trim().to_owned());
                if name.eq_ignore_ascii_case("etag") {
                    answer.etag = value;
                } else if name.eq_ignore_ascii_case("location") {
                    answer.location = value;
                }
            }
            return Some(answer);
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl Curl {
    /// Run the program once: its answer, or why there is none, with the program's own exit code
    /// where it gave one.
    fn run(&self, request: &Request<'_>) -> Result<Answer, (Failure, Option<i32>)> {
        use std::io::Read as _;
        use std::process::{Command, Stdio};

        /// Room for the headers beside the body.
        const HEADERS: usize = 64 * 1024;

        let too_large = || (Failure::other("the answer is too large"), None);
        let mut child = Command::new(&self.program)
            .args(Self::arguments(request))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => (Failure::NoCurl, None),
                _ => (Failure::other(format!("curl did not start: {err}")), None),
            })?;
        let mut output = Vec::new();
        let most = request.limit + HEADERS;
        let read = child
            .stdout
            .take()
            .map(|stdout| stdout.take(most as u64 + 1).read_to_end(&mut output));
        // An older curl holds an answer of unannounced length to no size, and one that came
        // packed to its packed size.
        if output.len() > most {
            let _ = child.kill();
        }
        let ended = child.wait();
        if output.len() > most {
            return Err(too_large());
        }
        match (read, ended) {
            (Some(Ok(_)), Ok(status)) if status.success() => {
                let answer = Self::answer(&output)
                    .ok_or_else(|| (Failure::other("curl's output has no answer"), None))?;
                if answer.body.len() > request.limit {
                    return Err(too_large());
                }
                Ok(answer)
            }
            (_, Ok(status)) => Err((
                Failure::other(format!("curl ended with {status}")),
                status.code(),
            )),
            (_, Err(err)) => Err((Failure::other(format!("curl: {err}")), None)),
        }
    }

    /// Whether curl's exit `code` says that it cannot unpack: 2, an option its library does not
    /// support; 4, a feature it was built without; 61, a packing it does not know.
    const fn cannot_unpack(code: Option<i32>) -> bool {
        matches!(code, Some(2 | 4 | 61))
    }
}

#[cfg(any(target_os = "linux", test))]
impl Transport for Curl {
    fn get(&self, request: &Request<'_>) -> Result<Answer, Failure> {
        let until = Instant::now() + request.within;
        match self.run(request) {
            // A curl built without zlib: the same again, not packed, in the time that is left.
            Err((failure, code)) if request.gzip && Self::cannot_unpack(code) => {
                let within = until.saturating_duration_since(Instant::now());
                if within.is_zero() {
                    return Err(failure);
                }
                log::info!("curl cannot unpack ({failure:?}): asking for it unpacked");
                self.run(&Request {
                    gzip: false,
                    within,
                    ..*request
                })
                .map_err(|(failure, _)| failure)
            }
            outcome => outcome.map_err(|(failure, _)| failure),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A transport that gives the answers it was made with, and remembers what it was asked.
    #[derive(Default)]
    pub(crate) struct Fake {
        answers: Mutex<Vec<Result<Answer, Failure>>>,
        asked: Mutex<Vec<(String, Option<String>)>>,
    }

    impl Fake {
        pub(crate) fn new(answers: impl IntoIterator<Item = Result<Answer, Failure>>) -> Self {
            let mut answers: Vec<_> = answers.into_iter().collect();
            answers.reverse();
            Self {
                answers: Mutex::new(answers),
                asked: Mutex::default(),
            }
        }

        pub(crate) fn asked(&self) -> Vec<(String, Option<String>)> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Transport for Fake {
        fn get(&self, request: &Request<'_>) -> Result<Answer, Failure> {
            let etag = request.etag.map(str::to_owned);
            self.asked.lock().unwrap().push((request.url(), etag));
            if request.server == Server::GitHub {
                // The update check's request is what it was before there was another.
                assert!(request.within <= TIME_LIMIT);
                assert_eq!(
                    (request.accept, request.limit, request.gzip),
                    (ACCEPT, SIZE_LIMIT, false)
                );
            }
            self.answers
                .lock()
                .unwrap()
                .pop()
                .unwrap_or_else(|| Err(Failure::other("nothing more to say")))
        }
    }

    /// GitHub's answer for a stable release tagged `tag`.
    pub(crate) fn release(tag: &str) -> Answer {
        Answer {
            status: 200,
            etag: Some(format!("W/\"{}\"", tag.replace(' ', ""))),
            body: format!(
                r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"html_url":"https://evil.example/"}}"#
            )
            .into_bytes(),
            ..Answer::default()
        }
    }

    fn status(status: u16) -> Answer {
        Answer {
            status,
            ..Answer::default()
        }
    }

    #[test]
    fn a_tag_is_a_v_three_numbers_and_nothing_else() {
        for tag in ["v1.1.2", "v0.0.0", "v10.20.4294967295"] {
            assert!(Release::from_tag(tag).is_some(), "{tag}");
        }
        for tag in [
            "",
            "v",
            "1.1.2",
            "V1.1.2",
            "v1.1",
            "v1.1.2.3",
            "v1..2",
            "v1.1.2-rc.1",
            "v1.1.2+x",
            "v1.1.+2",
            "v1.1.-2",
            " v1.1.2",
            "v1.1.2 ",
            "v1.1.2\n",
            "v1.1.2/../../evil",
            "v1.1.2?x",
            "v1.1.\u{0662}",
            "v4294967296.0.0",
            "v0000000000000000000000000000000001.0.0",
        ] {
            assert!(Release::from_tag(tag).is_none(), "{tag:?}");
        }
        assert_eq!(
            Release::from_tag("v1.1.2").unwrap().page(),
            "https://github.com/blackixxce12/CrossFX/releases/tag/v1.1.2"
        );
    }

    #[test]
    fn versions_are_compared_by_number_and_a_candidate_is_older_than_its_release() {
        let newer = |tag: &str, running: &str| Release::from_tag(tag).unwrap().newer_than(running);
        assert!(newer("v1.1.2", "1.1.1"));
        assert!(newer("v1.1.10", "1.1.9"));
        assert!(newer("v1.2.0", "1.1.99"));
        assert!(newer("v2.0.0", "1.99.99"));
        assert!(!newer("v1.1.1", "1.1.1"));
        assert!(!newer("v1.1.0", "1.1.1"));
        assert!(newer("v1.1.1", "1.1.1-rc.1"));
        assert!(!newer("v1.1.0", "1.1.1-rc.1"));
        assert!(!newer("v1.1.1", "1.1.1+build-5"));
        assert!(!newer("v9.9.9", "unknown"));
        // This build's own version is one that can be compared.
        assert!(newer("v4000.0.0", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn a_request_is_due_a_day_after_the_last_and_a_clock_set_back_starts_a_day() {
        let now = 1_800_000_000;
        assert_eq!(due(None, now), Due::Now);
        assert_eq!(due(Some(now), now), Due::Later);
        assert_eq!(due(Some(now - DAY + 1), now), Due::Later);
        assert_eq!(due(Some(now - DAY), now), Due::Now);
        assert_eq!(due(Some(now + 1), now), Due::ClockWentBack);
        assert_eq!(due(Some(i64::MAX), now), Due::ClockWentBack);
        assert_eq!(due(Some(i64::MIN), now), Due::Now);
    }

    #[test]
    fn a_first_answer_is_kept_with_its_etag_and_the_next_request_carries_it() {
        let fake = Fake::new([Ok(release("v1.1.2")), Ok(status(304))]);
        let first = check(&fake, &Kept::default(), 100).unwrap();
        assert_eq!(first.latest.as_deref(), Some("v1.1.2"));
        assert_eq!(first.checked, Some(100));
        let second = check(&fake, &first, 200).unwrap();
        assert_eq!(
            second,
            Kept {
                checked: Some(200),
                ..first
            }
        );
        assert_eq!(
            fake.asked(),
            [
                (LATEST.to_owned(), None),
                (LATEST.to_owned(), Some("W/\"v1.1.2\"".to_owned())),
            ]
        );
    }

    #[test]
    fn an_etag_goes_out_only_beside_a_release_and_only_if_it_is_one() {
        let with = |etag: &str, latest: Option<&str>| Kept {
            etag: Some(etag.to_owned()),
            latest: latest.map(str::to_owned),
            ..Kept::default()
        };
        assert!(with("\"a\"", Some("v1.0.0")).condition().is_some());
        for kept in [
            with("\"a\"", None),
            with("\"a\"", Some("latest")),
            with("a", Some("v1.0.0")),
            with("\"", Some("v1.0.0")),
            with("\"a\r\nCookie: b\"", Some("v1.0.0")),
            with("\"a\"b\"", Some("v1.0.0")),
        ] {
            assert_eq!(kept.condition(), None, "{kept:?}");
        }
        // A 304 nobody asked for says nothing.
        assert!(check(&Fake::new([Ok(status(304))]), &Kept::default(), 1).is_err());
    }

    #[test]
    fn a_refusal_or_an_answer_that_is_no_stable_release_is_a_failure() {
        let json = |body: &str| Answer {
            status: 200,
            body: body.as_bytes().to_vec(),
            ..Answer::default()
        };
        let mut large = release("v9.0.0");
        large.body.resize(SIZE_LIMIT + 1, b' ');
        let deep = "[".repeat(100_000);
        for answer in [
            status(403),
            status(404),
            status(429),
            status(500),
            status(0),
            json(""),
            json("null"),
            json("{}"),
            json("<html>Log in to this network</html>"),
            json(&deep),
            json(r#"{"tag_name":"v9.0.0"}"#),
            json(r#"{"tag_name":"v9.0.0","draft":true,"prerelease":false}"#),
            json(r#"{"tag_name":"v9.0.0","draft":false,"prerelease":true}"#),
            json(r#"{"tag_name":9,"draft":false,"prerelease":false}"#),
            release("v9.0.0-rc.1"),
            release("v9.0.0/../../../evil"),
            large,
        ] {
            let shown = format!("{:?}", answer.status);
            assert!(
                check(&Fake::new([Ok(answer)]), &Kept::default(), 1).is_err(),
                "{shown}"
            );
        }
        assert_eq!(
            check(&Fake::new([Err(Failure::NoCurl)]), &Kept::default(), 1),
            Err(Failure::NoCurl)
        );
    }

    #[test]
    fn a_redirect_is_followed_on_the_same_host_alone_and_not_for_ever() {
        let to = |url: &str| {
            Ok(Answer {
                status: 301,
                location: Some(url.to_owned()),
                ..Answer::default()
            })
        };
        let renamed = "https://api.github.com/repositories/1/releases/latest";
        let fake = Fake::new([to(renamed), Ok(release("v1.1.2"))]);
        assert!(check(&fake, &Kept::default(), 1).is_ok());
        assert_eq!(fake.asked()[1].0, renamed);
        for elsewhere in [
            "http://api.github.com/x",
            "https://api.github.com.evil.example/x",
            "https://api.github.com@evil.example/x",
            "https://evil.example/",
            "//evil.example/",
            "/repositories/1",
            "https://api.github.com/a b",
            "https://api.github.com/a\r\nb",
            "",
        ] {
            let fake = Fake::new([to(elsewhere), Ok(release("v1.1.2"))]);
            assert!(check(&fake, &Kept::default(), 1).is_err(), "{elsewhere:?}");
            assert_eq!(fake.asked().len(), 1, "{elsewhere:?}");
        }
        let fake = Fake::new((0..9).map(|_| to(renamed)));
        assert!(check(&fake, &Kept::default(), 1).is_err());
        assert_eq!(fake.asked().len(), 1 + REDIRECTS);
    }

    #[test]
    fn a_version_is_untold_until_it_is_told_and_only_while_it_is_newer() {
        let mut kept = Kept {
            latest: Some("v1.1.2".to_owned()),
            ..Kept::default()
        };
        assert_eq!(kept.untold("1.1.1").unwrap().version(), "1.1.2");
        assert_eq!(kept.untold("1.1.2"), None);
        kept.told = Some("v1.1.2".to_owned());
        assert_eq!(kept.untold("1.1.1"), None);
        assert!(kept.newer("1.1.1").is_some());
        kept.latest = Some("v1.1.3".to_owned());
        assert!(kept.untold("1.1.1").is_some());
        // A file someone wrote into names no page of its own.
        kept.latest = Some("https://evil.example/".to_owned());
        assert_eq!(kept.newer("1.1.1"), None);
    }

    #[test]
    fn what_is_kept_comes_back_from_its_file_and_a_broken_file_is_nothing_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("CrossFX").join(FILE_NAME);
        assert_eq!(Kept::load(&path), Kept::default());
        let kept = Kept {
            tried: Some(5),
            checked: Some(4),
            etag: Some("W/\"a\"".to_owned()),
            latest: Some("v1.1.2".to_owned()),
            told: None,
        };
        kept.save(&path).expect("saved");
        assert_eq!(Kept::load(&path), kept);
        std::fs::write(&path, "tried = \"yes\"").unwrap();
        assert_eq!(Kept::load(&path), Kept::default());
    }

    #[test]
    fn curl_is_held_to_https_to_one_address_and_to_the_limits() {
        let request = Request::for_updates(LATEST, Some("W/\"a\""), TIME_LIMIT).unwrap();
        assert_eq!(request.url(), LATEST);
        let arguments = Curl::arguments(&request);
        assert_eq!(
            arguments.join(" "),
            "--disable --silent --globoff --proto =https --max-redirs 0 --include \
             --suppress-connect-headers --user-agent CrossFX \
             --header Accept: application/vnd.github+json --max-filesize 1048576 --max-time 15 \
             --header If-None-Match: W/\"a\" \
             --url https://api.github.com/repos/blackixxce12/CrossFX/releases/latest"
        );
        assert!(!arguments.iter().any(|a| a == "--location" || a == "-L"));
        // The other server's: packed, and larger; nothing else is different.
        let list = Request {
            server: Server::Opra,
            path: "database_v1.jsonl",
            accept: "Accept: */*",
            etag: None,
            within: Duration::from_secs(60),
            limit: 32 * 1024 * 1024,
            gzip: true,
        };
        assert_eq!(
            Curl::arguments(&list).join(" "),
            "--disable --silent --globoff --proto =https --max-redirs 0 --include \
             --suppress-connect-headers --user-agent CrossFX \
             --header Accept: */* --max-filesize 33554432 --max-time 60 --compressed \
             --url https://opra.roonlabs.net/database_v1.jsonl"
        );
    }

    #[test]
    fn there_are_two_servers_and_each_address_is_its_hosts() {
        for (server, host) in [
            (Server::GitHub, "api.github.com"),
            (Server::Opra, "opra.roonlabs.net"),
        ] {
            assert_eq!(server.host(), host);
            assert_eq!(server.origin(), format!("https://{host}/"));
        }
        assert!(Request::for_updates("https://opra.roonlabs.net/x", None, TIME_LIMIT).is_none());
    }

    #[test]
    fn only_a_curl_that_cannot_unpack_is_asked_again() {
        for code in [2, 4, 61] {
            assert!(Curl::cannot_unpack(Some(code)), "{code}");
        }
        // Not found, no connection, too large, too slow, a certificate, a signal.
        for code in [
            Some(6),
            Some(7),
            Some(63),
            Some(28),
            Some(60),
            Some(0),
            None,
        ] {
            assert!(!Curl::cannot_unpack(code), "{code:?}");
        }
    }

    #[test]
    fn the_answer_is_read_from_curls_output_past_interim_ones() {
        let answer = Curl::answer(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 200 \r\nETag: W/\"a\"\r\nx: y\r\n\r\n{\r\n\r\n}",
        )
        .unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.etag.as_deref(), Some("W/\"a\""));
        assert_eq!(answer.body, b"{\r\n\r\n}");
        let moved = Curl::answer(b"HTTP/1.1 301 Moved\r\nlocation: https://x/\r\n\r\n").unwrap();
        assert_eq!(moved.location.as_deref(), Some("https://x/"));
        for broken in [&b""[..], b"HTTP/2 200", b"\r\n\r\n", b"HTTP/2 x\r\n\r\n"] {
            assert_eq!(Curl::answer(broken), None);
        }
    }

    #[test]
    fn without_a_curl_program_the_failure_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        let curl = Curl {
            program: dir.path().join("no-curl-here"),
        };
        let request = Request::for_updates(LATEST, None, TIME_LIMIT).unwrap();
        assert_eq!(curl.get(&request), Err(Failure::NoCurl));
        let packed = Request {
            gzip: true,
            ..request
        };
        assert_eq!(curl.get(&packed), Err(Failure::NoCurl));
    }
}
