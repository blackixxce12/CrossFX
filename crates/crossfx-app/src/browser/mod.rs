//! The browser side of the speed modes (item 3.10, `speed-modes/design.md` §2.2): the loopback
//! server the userscript polls, and the secrets it shares with it.
//!
//! The speed modes change each player's `playbackRate` in the browser, through a userscript the
//! user installs once in Tampermonkey, Violentmonkey or ScriptCat. The script asks CrossFX for the
//! mode over HTTP on `127.0.0.1`, on one of four fixed ports ([`PORT_CANDIDATES`]).
//!
//! - [`secrets`]: `browser.toml`, the script's key, proof and event token, generated together and
//!   kept out of every URL, status, log and page;
//! - [`http`]: the HTTP/1.1 subset, its limits and the rate limit;
//! - [`api`]: the routes, the request checks of §7.2 in order, the served snapshot with its
//!   `version` and `mode_since`, the clients table and the reverb gate, the install nonces;
//! - `site_print`: the keyed fingerprints by which a frame's site is matched with the rules;
//! - [`script`]: the served userscript, its template filled;
//! - [`page`]: the landing page and the "Link expired" page;
//! - [`managers`]: the managers CrossFX knows, and ScriptCat's release-time switch;
//! - [`Server`]: the threads — one accepting, four serving — bound to `127.0.0.1` only.
//!
//! Who runs it and when it listens is the app's to decide (design §2.2: the primary instance,
//! while the speed modes are shown and a mode is chosen, a script was seen, or a link is alive).

pub mod api;
pub mod http;
pub mod managers;
pub mod page;
pub mod peer;
pub mod script;
pub mod secrets;
pub(crate) mod site_print;

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{RecvTimeoutError, TrySendError};

pub use api::{BrowserEvent, BrowserStatus, Heard, ReverbParams, ServedPage, Snapshot};
use api::{Context, Core, CoreSetup};
use http::{ReadError, Response, TokenBucket};
use managers::ManagerStatus;
use secrets::{BrowserFile, Origin};

/// The ports the server tries, and the scripts search, in order: IANA-unassigned, below both
/// ephemeral ranges, and in different thousands, so that one excluded range of Hyper-V cannot
/// cover them all (design §2.2; the owner's answer 9.13). The port CrossFX last listened on for a
/// whole run ([`secrets::BrowserFile::last_port`]) comes first ([`port_order`]).
///
/// Tests never bind these: a CrossFX may be running on the machine (design §8.1).
pub const PORT_CANDIDATES: [u16; 4] = [27463, 21463, 23463, 25463];

/// The ports in the order the server tries them and a new script searches them: `last_port`
/// first when it is one of [`PORT_CANDIDATES`], then the others in their own order, each once.
#[must_use]
pub fn port_order(last_port: Option<u16>) -> Vec<u16> {
    let mut order = Vec::with_capacity(PORT_CANDIDATES.len());
    if let Some(port) = last_port.filter(|port| PORT_CANDIDATES.contains(port)) {
        order.push(port);
    }
    for port in PORT_CANDIDATES {
        if !order.contains(&port) {
            order.push(port);
        }
    }
    order
}

/// The kind of request that made an install link (design §5.2, V2-1). Only an `install` link
/// opens the script in a second tab; the landing page's first line differs per kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NonceKind {
    /// «Установить скрипт для браузера…», «Обновить…», «Установить заново…», the notices'
    /// buttons.
    Install,
    /// «Проверить»: the landing page only, to see whether the script answers.
    Check,
    /// «Скопировать ссылку», `--browser-install-url`, D-Bus `BrowserInstallUrl()`.
    Link,
}

impl NonceKind {
    /// The page's `data-nonce-kind`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Check => "check",
            Self::Link => "link",
        }
    }
}

/// The queue between the accepting thread and the workers (design §2.2: a full queue drops the
/// connection).
const QUEUE: usize = 32;
/// The workers.
const WORKERS: usize = 4;
/// A worker's stack.
const WORKER_STACK: usize = 64 * 1024;
/// How long `stop` serves Normal before it closes (design §2.2).
pub const STOP_GRACE: Duration = Duration::from_secs(1);
/// The rate limit (design §2.2): 200 requests a second, a burst of 100, for the requests that
/// name the key header and, in a bucket of its own, for all the others.
pub const RATE_LIMIT: (f64, f64) = (200.0, 100.0);

/// What a server starts with.
pub struct ServerConfig {
    /// The ports to try, in order: [`port_order`] of `browser.toml`'s `last_port` in CrossFX;
    /// port 0 or test-only ports in the tests, never the real candidates.
    pub ports: Vec<u16>,
    /// `browser.toml` as loaded.
    pub file: BrowserFile,
    /// Where it lives, for the writes of `script_seen`, `last_seen_day` and `last_port`; `None`
    /// writes nothing (the tests).
    pub file_path: Option<PathBuf>,
    /// Where its secrets came from: new ones are written before any script carrying them is
    /// served.
    pub file_origin: Origin,
    /// ScriptCat's status ([`managers::SCRIPTCAT_STATUS`]).
    pub scriptcat: ManagerStatus,
    /// How long [`Server::stop`] serves Normal first ([`STOP_GRACE`]).
    pub stop_grace: Duration,
    /// The rate limit, requests a second and burst ([`RATE_LIMIT`]); each of the two buckets, the
    /// key-bearing requests' and the others', has it.
    pub rate_limit: (f64, f64),
    /// Where the server's events go: the app's waking channel.
    pub notify: Arc<dyn Fn(BrowserEvent) + Send + Sync>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("ports", &self.ports)
            .field("file", &self.file)
            .field("file_origin", &self.file_origin)
            .field("scriptcat", &self.scriptcat)
            .finish_non_exhaustive()
    }
}

/// Why the server did not start.
#[derive(Debug)]
pub enum StartError {
    /// Every port was held by another program (status `ports_busy`).
    PortsBusy,
    /// A thread could not be started.
    Io(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PortsBusy => f.write_str("every port of the browser server is in use"),
            Self::Io(err) => write!(f, "the browser server could not start: {err}"),
        }
    }
}

impl std::error::Error for StartError {}

/// The claim on a housekeeping round: at most one worker every 250 ms, whichever comes first
/// after a request or on a timeout (design §2.2, fix r-11).
#[derive(Debug, Default)]
pub struct Housekeeping {
    last_ms: AtomicU64,
}

impl Housekeeping {
    /// Claim the round due at `now_ms`: true for exactly one caller once 250 ms have passed
    /// since the last claimed round.
    pub fn claim(&self, now_ms: u64) -> bool {
        let last = self.last_ms.load(Ordering::Acquire);
        now_ms.saturating_sub(last) >= api::HOUSEKEEPING_MS
            && self
                .last_ms
                .compare_exchange(last, now_ms, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}

/// What the threads share.
struct Shared {
    core: Mutex<Core>,
    /// The rate limit of the requests that name the key header: the script's.
    bucket: Mutex<TokenBucket>,
    /// The same limit for every other request, a web page's included: a page cannot send the key
    /// header cross-origin, so what it floods can never spend the script's tokens (review finding
    /// e20-1).
    keyless_bucket: Mutex<TokenBucket>,
    file: Mutex<(BrowserFile, Option<PathBuf>, bool)>,
    housekeeping: Housekeeping,
    stopping: AtomicBool,
    /// Connections proven to come from another OS user, dropped unanswered ([`peer`]).
    other_users: AtomicU64,
    /// Connections on Windows whose client could not be proven this user's, dropped unanswered
    /// ([`peer::Peer::Unproven`]).
    unidentified_clients: AtomicU64,
    /// Who is on the other end of a connection: [`peer::of`]; a stand-in in the tests, which
    /// cannot be another user.
    check: fn(&TcpStream) -> peer::Peer,
    /// The reasons of refusal already logged ([`peer::Unproven::log_once_to`]): the run's own
    /// [`peer::LOGGED`]; a mask of their own in the tests, so a test sees what this server
    /// logged and nothing another test did (review finding v6-1).
    logged: &'static AtomicU16,
    start: Instant,
    notify: Arc<dyn Fn(BrowserEvent) + Send + Sync>,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dispatch(&self, events: Vec<BrowserEvent>) {
        for event in events {
            (self.notify)(event);
        }
    }

    /// One housekeeping round, if this worker claims it.
    fn maybe_housekeep(&self) {
        let now = self.now_ms();
        if !self.housekeeping.claim(now) {
            return;
        }
        let (events, file_update) = {
            let mut core = self.core();
            core.housekeep(now);
            (core.take_events(), core.take_file_update())
        };
        self.dispatch(events);
        if let Some((seen, day)) = file_update {
            let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
            file.0.script_seen = seen;
            file.0.last_seen_day = day;
            if let Some(path) = file.1.clone()
                && let Err(err) = file.0.save(&path)
            {
                log::warn!("{}: {err}", path.display());
            }
        }
    }

    /// Serve one connection, accepted at `accepted`: the head must have come within 2 s of the
    /// accept, however long it waited in the queue (§2.2, review finding pa8). Before a byte is
    /// read, the client is checked ([`peer`]): another OS user's connection gets no answer at
    /// all, on Linux and Windows; on Windows neither does one whose client process could not be
    /// proven this user's (counted apart, its reason logged once).
    fn serve(&self, mut stream: TcpStream, accepted: Instant) {
        match (self.check)(&stream) {
            peer::Peer::SameUser | peer::Peer::Unknown => {}
            peer::Peer::OtherUser => {
                self.other_users.fetch_add(1, Ordering::Relaxed);
                return;
            }
            peer::Peer::Unproven(why) => {
                self.unidentified_clients.fetch_add(1, Ordering::Relaxed);
                why.log_once_to(self.logged);
                return;
            }
        }
        let deadline = accepted + http::READ_DEADLINE;
        let response = match http::read_head(&mut stream, deadline) {
            Ok(head) => self.answer(&head),
            Err(ReadError::TooLarge) => Response::empty(431),
            Err(ReadError::TimedOut | ReadError::Closed) => return,
        };
        http::write_response(&mut stream, &response);
    }

    fn answer(&self, head: &[u8]) -> Response {
        let now = self.now_ms();
        // Which bucket the request spends from is told from the head's bytes, before the parse:
        // a refused request still costs no allocation. The key itself is checked later, by the API.
        let bucket = if http::carries_key(head) {
            &self.bucket
        } else {
            &self.keyless_bucket
        };
        let allowed = bucket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(now);
        if !allowed {
            return Response::empty(503).header("Retry-After", "1");
        }
        let request = match http::parse(head) {
            Ok(request) => request,
            Err(refusal) => return Response::empty(refusal.status()),
        };
        let language = crossfx_core::i18n::current();
        let context = Context {
            now_ms: now,
            day: secrets::unix_day(SystemTime::now()),
            language: &language,
            tr: &crossfx_core::i18n::tr,
        };
        let (response, events) = {
            let mut core = self.core();
            let response = core.handle(&request, &context);
            (response, core.take_events())
        };
        self.dispatch(events);
        response
    }
}

/// The running server.
pub struct Server {
    shared: Arc<Shared>,
    addr: SocketAddr,
    /// The preferred port (the first of the order) when another program held it.
    taken_port: Option<u16>,
    stop_grace: Duration,
    accept: Option<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("addr", &self.addr)
            .field("taken_port", &self.taken_port)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Bind the first free port of `config.ports` on `127.0.0.1` and start serving Normal.
    ///
    /// # Errors
    /// [`StartError::PortsBusy`] when no port could be bound; [`StartError::Io`] when a thread
    /// could not be started.
    pub fn start(config: ServerConfig) -> Result<Self, StartError> {
        Self::start_checked(config, peer::of, &peer::LOGGED)
    }

    /// [`Self::start`], with `check` judging each connection before a byte is read and the
    /// reasons of its refusals logged once each against `logged`.
    fn start_checked(
        config: ServerConfig,
        check: fn(&TcpStream) -> peer::Peer,
        logged: &'static AtomicU16,
    ) -> Result<Self, StartError> {
        let (listener, port) = config
            .ports
            .iter()
            .find_map(
                |&port| match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                    Ok(listener) => Some((listener, port)),
                    Err(err) => {
                        log::info!("browser server: 127.0.0.1:{port}: {err}");
                        None
                    }
                },
            )
            .ok_or(StartError::PortsBusy)?;
        let addr = listener.local_addr().map_err(StartError::Io)?;
        let taken_port = config.ports.first().copied().filter(|&first| first != port);

        // New secrets reach the disk before any script carrying them is served.
        let mut saved = true;
        if config.file_origin != Origin::Read
            && let Some(path) = &config.file_path
            && let Err(err) = config.file.save(path)
        {
            log::warn!("{}: {err}", path.display());
            saved = false;
        }
        // The heavy one-time work off the workers' small stacks.
        script::warm_up();

        let core = Core::new(CoreSetup {
            instance: instance_id().map_err(StartError::Io)?,
            secrets: config.file.secrets().clone(),
            port: addr.port(),
            ports: port_order(config.file.last_port),
            scriptcat: config.scriptcat,
            sites: script::SiteLists::current(),
            script_seen: config.file.script_seen,
            last_seen_day: config.file.last_seen_day,
        });
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            bucket: Mutex::new(TokenBucket::new(config.rate_limit.0, config.rate_limit.1)),
            keyless_bucket: Mutex::new(TokenBucket::new(config.rate_limit.0, config.rate_limit.1)),
            file: Mutex::new((config.file, config.file_path, saved)),
            housekeeping: Housekeeping::default(),
            stopping: AtomicBool::new(false),
            other_users: AtomicU64::new(0),
            unidentified_clients: AtomicU64::new(0),
            check,
            logged,
            start: Instant::now(),
            notify: config.notify,
        });

        let (tx, rx) = crossbeam_channel::bounded::<(TcpStream, Instant)>(QUEUE);
        let mut workers = Vec::with_capacity(WORKERS);
        for index in 0..WORKERS {
            let rx = rx.clone();
            let shared = Arc::clone(&shared);
            let worker = std::thread::Builder::new()
                .name(format!("crossfx-browser-{index}"))
                .stack_size(WORKER_STACK)
                .spawn(move || {
                    loop {
                        match rx.recv_timeout(Duration::from_millis(api::HOUSEKEEPING_MS)) {
                            Ok((stream, accepted)) => {
                                shared.serve(stream, accepted);
                                shared.maybe_housekeep();
                            }
                            Err(RecvTimeoutError::Timeout) => shared.maybe_housekeep(),
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })
                .map_err(StartError::Io)?;
            workers.push(worker);
        }
        drop(rx);
        let accept_shared = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("crossfx-browser-accept".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if accept_shared.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else {
                        // Out of handles for a moment: do not spin.
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    };
                    match tx.try_send((stream, Instant::now())) {
                        Ok(()) => {}
                        // A full queue drops the connection (design §2.2).
                        Err(TrySendError::Full(stream)) => drop(stream),
                        Err(TrySendError::Disconnected(_)) => break,
                    }
                }
            })
            .map_err(StartError::Io)?;
        Ok(Self {
            shared,
            addr,
            taken_port,
            stop_grace: config.stop_grace,
            accept: Some(accept),
            workers,
        })
    }

    /// The address listened on.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Whether the first port of the order was held by another program, so that CrossFX
    /// listens on a later one (design §2.2: the notice, and `preferred_port_taken`).
    #[must_use]
    pub const fn preferred_port_taken(&self) -> bool {
        self.taken_port.is_some()
    }

    /// The notice for the window and Settings ▸ Browser while the preferred port is held by
    /// another program (design §2.2, [`page::port_notice`]); `None` on the preferred port.
    #[must_use]
    pub fn port_notice(&self, tr: &dyn Fn(&str) -> String) -> Option<String> {
        self.taken_port
            .map(|taken| page::port_notice(taken, self.addr.port(), tr))
    }

    /// Serve a new snapshot ([`api::Core::publish`]).
    pub fn publish(&self, snapshot: Snapshot) {
        let now = self.shared.now_ms();
        let events = {
            let mut core = self.shared.core();
            core.publish(snapshot, now);
            core.take_events()
        };
        self.shared.dispatch(events);
    }

    /// Whether CrossFX's Hall is engaged by the gate.
    #[must_use]
    pub fn engaged(&self) -> bool {
        self.shared.core().engaged()
    }

    /// The instance id (no secret: every answer carries it).
    #[must_use]
    pub fn instance(&self) -> String {
        self.shared.core().instance().to_owned()
    }

    /// What was heard of the scripts ([`api::Core::heard`]).
    #[must_use]
    pub fn heard(&self) -> Heard {
        let now = self.shared.now_ms();
        self.shared.core().heard(now)
    }

    /// Have the next question of a script told at once ([`BrowserEvent::ScriptHeard`]).
    pub fn tell_when_heard(&self) {
        self.shared.core().tell_when_heard();
    }

    /// The served `version` and `mode_since`.
    #[must_use]
    pub fn versions(&self) -> (u64, u64) {
        let core = self.shared.core();
        (core.version(), core.mode_since())
    }

    /// Whether an install link is alive.
    #[must_use]
    pub fn has_live_nonce(&self) -> bool {
        let now = self.shared.now_ms();
        self.shared.core().has_live_nonce(now)
    }

    /// A new install link of `kind`; its landing URL. An `install` link opens the script in a
    /// second tab by itself ([`BrowserEvent::OpenScript`]).
    ///
    /// # Errors
    /// New secrets could not be written to `browser.toml` (a script served now would stop
    /// working at the next start), or the random source failed.
    pub fn new_nonce(&self, kind: NonceKind) -> std::io::Result<String> {
        {
            let mut file = self
                .shared
                .file
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !file.2 {
                match file.1.clone() {
                    Some(path) => {
                        file.0.save(&path)?;
                        file.2 = true;
                    }
                    None => file.2 = true,
                }
            }
        }
        let now = self.shared.now_ms();
        self.shared.core().new_nonce(kind, now)
    }

    /// Whether some frame asks for CrossFX's own reverb now, ignoring `crossfx_available` (the
    /// raw gate the APO Custom handshake needs; [`Core::wants_reverb`]).
    #[must_use]
    pub fn wants_reverb(&self) -> bool {
        let now = self.shared.now_ms();
        self.shared.core().wants_reverb(now)
    }

    /// The server's part of the status.
    #[must_use]
    pub fn status(&self) -> BrowserStatus {
        let now = self.shared.now_ms();
        let today = secrets::unix_day(SystemTime::now());
        let mut status = self.shared.core().status(now, today);
        status.listening = Some(self.addr.to_string());
        status.preferred_port_taken = self.preferred_port_taken();
        status.other_users = self.shared.other_users.load(Ordering::Relaxed);
        status.unidentified_clients = self.shared.unidentified_clients.load(Ordering::Relaxed);
        status
    }

    /// Stop: serve Normal (`rate: null`, a new version) for the grace time, so that playing
    /// frames restore within one poll, then close the port and join the threads. A port that
    /// served the whole run becomes `browser.toml`'s `last_port`.
    pub fn stop(mut self) {
        self.publish(Snapshot::normal());
        std::thread::sleep(self.stop_grace);
        self.close();
        let port = self.addr.port();
        let mut file = self
            .shared
            .file
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if PORT_CANDIDATES.contains(&port) && file.0.last_port != Some(port) {
            file.0.last_port = Some(port);
            if let Some(path) = file.1.clone()
                && let Err(err) = file.0.save(&path)
            {
                log::warn!("{}: {err}", path.display());
            }
        }
    }

    /// Close the port and join the threads, with no grace.
    fn close(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        // Wake the accepting thread with one connection to its own port.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.accept.is_some() {
            self.close();
        }
    }
}

/// A new instance id: 16 random hex digits.
fn instance_id() -> std::io::Result<String> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).map_err(|err| {
        std::io::Error::other(format!("the system's random source failed: {err}"))
    })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests;
