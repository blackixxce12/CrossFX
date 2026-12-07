//! Linux's global keyboard shortcuts: the desktop's `org.freedesktop.portal.GlobalShortcuts`.
//!
//! A Wayland client cannot take a key for itself, and the portal is the sanctioned way around it:
//! CrossFX names the commands it has ([`HotkeyCommand`]), the desktop asks the user which keys run
//! them and remembers the answer under the application's id and the commands' own, and an
//! `Activated` signal says that one was pressed. CrossFX proposes no keys.
//!
//! The portal is spoken to only once Settings has been opened, to learn whether there is one
//! ([`PortalEvent::Available`]), or at the start when the user set the shortcuts up before
//! (`Settings::hotkeys`). A session is made only for "Set up shortcuts…" and for that start: binding
//! again is how a run gets the keys the desktop remembers, without asking again.
//!
//! An application outside a sandbox has no id the portal can read, so CrossFX first tells it its
//! own (`org.freedesktop.host.portal.Registry`); where that interface is missing the portal works
//! the id out from the systemd unit the desktop started CrossFX in.
//!
//! The portal can restart under CrossFX: an update, a compositor's start-up script. Its sessions go
//! with it, so the bus is asked to say when its name changes hands: CrossFX tells the new one its id,
//! and binds again what was bound.
//!
//! # Threads and runtimes
//!
//! As the suspend watcher ([`crate::sleep`]): a thread of its own, `crossfx-portal`, with a
//! current-thread tokio runtime. What it hears goes to the GUI thread over a channel that wakes it.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossfx_core::HotkeyCommand;
use tokio::sync::{mpsc, oneshot};
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, Variant};

use crate::sleep::until_stopped;
use crate::wake::WakingSender;

const BUS: &str = "org.freedesktop.DBus";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const REGISTRY: &str = "org.freedesktop.host.portal.Registry";

/// How long one call may take: the first may have to start the portal. The user's answer is not
/// waited for in a call, but for as long as it takes.
const CALL_TIMEOUT: Duration = Duration::from_secs(25);

/// Which bus the portal is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalBus {
    Session,
    /// A bus at this address: a private `dbus-daemon`, for the tests.
    Address(String),
}

/// What the portal's thread tells the GUI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalEvent {
    /// Whether the desktop has the portal. After `false` the thread ends.
    Available(bool),
    /// The shortcuts are set up: the keys of each command that has some, as the desktop words them.
    Bound(Vec<(HotkeyCommand, String)>),
    /// The user turned the desktop's dialog down.
    Cancelled,
    /// The portal did not do what it was asked.
    Failed,
    /// The session the shortcuts came through has ended.
    Closed,
    /// A shortcut was pressed.
    Activated(HotkeyCommand),
}

/// What each command does, in [`HotkeyCommand::ALL`]'s order, in the interface's language.
pub type Descriptions = [String; HotkeyCommand::COUNT];

/// The GUI thread's end. Dropping it ends the session, and with it the shortcuts.
#[derive(Debug)]
pub struct Portal {
    asks: mpsc::UnboundedSender<Descriptions>,
    /// Dropped to stop the thread.
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Portal {
    /// Look for the portal on `bus` and say on `events` what comes of it.
    #[must_use]
    pub fn start(bus: PortalBus, events: impl Into<WakingSender<PortalEvent>>) -> Self {
        let events = events.into();
        let (asks, asked) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("crossfx-portal".to_owned())
            .spawn(move || run(&bus, asked, &events, stopped))
            .map_err(|err| log::warn!("no shortcuts portal: its thread did not start ({err})"))
            .ok();
        Self {
            asks,
            stop: Some(stop),
            thread,
        }
    }

    /// Ask the desktop for the shortcuts. False when the thread has ended.
    #[must_use]
    pub fn set_up(&self, descriptions: Descriptions) -> bool {
        self.asks.send(descriptions).is_ok()
    }

    /// Whether the thread has ended: there was no portal, or the bus went.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::warn!("the shortcuts portal's thread panicked");
        }
    }
}

fn run(
    bus: &PortalBus,
    asked: mpsc::UnboundedReceiver<Descriptions>,
    events: &WakingSender<PortalEvent>,
    mut stopped: oneshot::Receiver<()>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            log::warn!("no shortcuts portal: its runtime did not start ({err})");
            let _ = events.send(PortalEvent::Available(false));
            return;
        }
    };
    // Everything zbus is dropped inside `block_on`, as in `crate::sleep`.
    runtime.block_on(async {
        let _ = until_stopped(serve(bus, asked, events), &mut stopped).await;
    });
}

async fn serve(
    bus: &PortalBus,
    mut asked: mpsc::UnboundedReceiver<Descriptions>,
    events: &WakingSender<PortalEvent>,
) {
    let (mut worker, mut signals) = match Worker::connect(bus, events).await {
        Ok(connected) => connected,
        Err(why) => {
            log::info!("no global shortcuts portal: {why}");
            let _ = events.send(PortalEvent::Available(false));
            return;
        }
    };
    worker.say(PortalEvent::Available(true));
    loop {
        match next(&mut asked, &mut signals).await {
            Next::Owner(owner) => worker.owned_by(&owner).await,
            Next::Asked(descriptions) => worker.set_up(descriptions).await,
            Next::Signal(message) => worker.heard(&message).await,
            Next::Over => break,
        }
    }
    log::warn!("the connection to the shortcuts portal closed");
    worker.say(PortalEvent::Closed);
}

/// What the bus passes on.
struct Signals {
    portal: MessageStream,
    /// `NameOwnerChanged` for the portal's name.
    owners: MessageStream,
}

enum Next {
    /// The portal's name has another owner, or none.
    Owner(String),
    Asked(Descriptions),
    Signal(Message),
    Over,
}

/// Whichever comes first: the portal's name changing hands, something to ask of it, or something it
/// says.
async fn next(asked: &mut mpsc::UnboundedReceiver<Descriptions>, signals: &mut Signals) -> Next {
    std::future::poll_fn(|cx| {
        while let Poll::Ready(changed) = Pin::new(&mut signals.owners).poll_next(cx) {
            let Some(changed) = changed else {
                return Poll::Ready(Next::Over);
            };
            let owner = changed.and_then(|changed| {
                let (_, _, owner) = changed.body().deserialize::<(String, String, String)>()?;
                Ok(owner)
            });
            match owner {
                Ok(owner) => return Poll::Ready(Next::Owner(owner)),
                Err(err) => log::debug!("an unreadable message from the bus: {err}"),
            }
        }
        if let Poll::Ready(asked) = asked.poll_recv(cx) {
            return Poll::Ready(asked.map_or(Next::Over, Next::Asked));
        }
        loop {
            match Pin::new(&mut signals.portal).poll_next(cx) {
                Poll::Ready(Some(Ok(message))) => return Poll::Ready(Next::Signal(message)),
                Poll::Ready(Some(Err(err))) => {
                    log::debug!("an unreadable message from the portal: {err}");
                }
                Poll::Ready(None) => return Poll::Ready(Next::Over),
                Poll::Pending => return Poll::Pending,
            }
        }
    })
    .await
}

/// What a portal's request is for; its answer comes as a signal on its path.
enum Step {
    /// `CreateSession`, with what to bind in it.
    Creating(Descriptions),
    /// `BindShortcuts` in this session.
    Binding(OwnedObjectPath),
}

struct Worker<'a> {
    connection: zbus::Connection,
    events: &'a WakingSender<PortalEvent>,
    /// The portal's own name on the bus: only its signals count. Empty while there is no portal.
    owner: String,
    version: u32,
    /// Makes each request's and session's token its own.
    tokens: u32,
    pending: Option<(OwnedObjectPath, Step)>,
    /// The session the shortcuts come through, and the keys it last had.
    bound: Option<(OwnedObjectPath, Vec<(HotkeyCommand, String)>)>,
    /// What was last asked for.
    last: Option<Descriptions>,
    /// Bound when the portal went: the next one is asked for it.
    again: Option<Descriptions>,
}

impl<'a> Worker<'a> {
    /// Connect, say who CrossFX is, and find the interface.
    async fn connect(
        bus: &PortalBus,
        events: &'a WakingSender<PortalEvent>,
    ) -> Result<(Self, Signals), String> {
        let address = match bus {
            PortalBus::Session => zbus::Address::session(),
            PortalBus::Address(address) => zbus::Address::try_from(address.as_str()),
        }
        .map_err(|err| format!("there is no session bus ({err})"))?;
        let connection = within(zbus::connection::Builder::address(address).build())
            .await
            .map_err(|err| format!("the session bus could not be reached ({err})"))?;
        let portal = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(PORTAL)
            .path_namespace(PATH);
        let owners = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(BUS)
            .interface(BUS)
            .member("NameOwnerChanged")
            .arg(0, PORTAL);
        let signals = Signals {
            portal: subscribe(&connection, portal).await?,
            owners: subscribe(&connection, owners).await?,
        };
        let mut worker = Self {
            connection,
            events,
            owner: String::new(),
            version: 0,
            tokens: 0,
            pending: None,
            bound: None,
            last: None,
            again: None,
        };
        worker.greet().await?;
        Ok((worker, signals))
    }

    /// Tell a portal CrossFX has not spoken to yet who CrossFX is, and find the interface.
    async fn greet(&mut self) -> Result<(), String> {
        // Before any other call on this connection, or the portal does not take it.
        let nothing: HashMap<&str, Variant<'_>> = HashMap::new();
        if let Err(err) = within(self.connection.call_method(
            Some(PORTAL),
            PATH,
            Some(REGISTRY),
            "Register",
            &(crossfx_core::identity::APP_ID, nothing),
        ))
        .await
        {
            log::debug!("the portal was not told CrossFX's id: {err}");
        }
        let reply = within(self.connection.call_method(
            Some(PORTAL),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(SHORTCUTS, "version"),
        ))
        .await
        .map_err(|err| err.to_string())?;
        let version: OwnedVariant = reply.body().deserialize().map_err(|err| err.to_string())?;
        self.version = u32::try_from(version).map_err(|err| err.to_string())?;
        self.owner = reply
            .header()
            .sender()
            .map(ToString::to_string)
            .unwrap_or_default();
        Ok(())
    }

    /// The portal's name is `owner`'s now. Its sessions and its open dialog went with the one
    /// before.
    async fn owned_by(&mut self, owner: &str) {
        if owner == self.owner {
            return;
        }
        if self.bound.take().is_some() {
            log::info!("the shortcuts portal went, and the shortcuts' session with it");
            self.again.clone_from(&self.last);
            self.say(PortalEvent::Closed);
        }
        if self.pending.take().is_some() {
            log::info!("the shortcuts portal went before it answered");
            self.say(PortalEvent::Failed);
        }
        self.owner.clear();
        if owner.is_empty() {
            return;
        }
        match self.greet().await {
            Ok(()) => {
                if let Some(descriptions) = self.again.take() {
                    self.set_up(descriptions).await;
                }
            }
            Err(why) => log::info!("the new shortcuts portal does not answer: {why}"),
        }
    }

    fn say(&self, event: PortalEvent) {
        // Nobody left to tell: the instance is on its way out, and the thread with it.
        let _ = self.events.send(event);
    }

    /// A call to the shortcuts' interface.
    async fn call<B>(&self, member: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::DynamicType,
    {
        within(
            self.connection
                .call_method(Some(PORTAL), PATH, Some(SHORTCUTS), member, body),
        )
        .await
    }

    /// A token no other request or session of this connection has.
    fn token(&mut self) -> String {
        self.tokens += 1;
        format!("crossfx{}", self.tokens)
    }

    /// "Set up shortcuts…", and a start that has them set up.
    async fn set_up(&mut self, descriptions: Descriptions) {
        if self.pending.is_some() {
            return;
        }
        self.again = None;
        if self.owner.is_empty()
            && let Err(why) = self.greet().await
        {
            log::warn!("the shortcuts portal does not answer: {why}");
            self.say(PortalEvent::Failed);
            return;
        }
        self.last = Some(descriptions.clone());
        // From its second version on the portal opens its own page for a session that is bound.
        if self.version >= 2
            && let Some((session, keys)) = &self.bound
        {
            let nothing: HashMap<&str, Variant<'_>> = HashMap::new();
            match self
                .call("ConfigureShortcuts", &(session, "", nothing))
                .await
            {
                Ok(_) => {
                    self.say(PortalEvent::Bound(keys.clone()));
                    return;
                }
                Err(err) => log::info!("the portal did not open its shortcuts page: {err}"),
            }
        }
        // A session is bound once: a new one, and the old one goes when the new one works.
        let options = HashMap::from([
            ("handle_token", Variant::from(self.token())),
            ("session_handle_token", Variant::from(self.token())),
        ]);
        let reply = self.call("CreateSession", &(options,)).await;
        self.asked(reply, Step::Creating(descriptions));
    }

    /// Wait for the answer to the request `reply` names.
    fn asked(&mut self, reply: zbus::Result<Message>, step: Step) {
        match reply.and_then(|reply| reply.body().deserialize::<OwnedObjectPath>()) {
            Ok(request) => self.pending = Some((request, step)),
            Err(err) => {
                log::warn!("the portal refused the shortcuts: {err}");
                self.say(PortalEvent::Failed);
            }
        }
    }

    async fn heard(&mut self, message: &Message) {
        let header = message.header();
        if header.sender().map(ToString::to_string).as_ref() != Some(&self.owner) {
            return;
        }
        let (Some(path), Some(interface), Some(member)) =
            (header.path(), header.interface(), header.member())
        else {
            return;
        };
        let body = message.body();
        match (interface.as_str(), member.as_str()) {
            (REQUEST, "Response") => {
                let ours = self
                    .pending
                    .as_ref()
                    .is_some_and(|(request, _)| request.as_str() == path.as_str());
                if ours && let Some((_, step)) = self.pending.take() {
                    let (code, results) = body
                        .deserialize::<(u32, HashMap<String, OwnedVariant>)>()
                        .unwrap_or((2, HashMap::new()));
                    self.answered(step, code, results).await;
                }
            }
            (SHORTCUTS, "Activated") => {
                let Ok((session, id, _, _)) = body.deserialize::<(
                    OwnedObjectPath,
                    String,
                    u64,
                    HashMap<String, OwnedVariant>,
                )>() else {
                    return;
                };
                if self.is_bound(session.as_str())
                    && let Some(command) = HotkeyCommand::from_key(&id)
                {
                    self.say(PortalEvent::Activated(command));
                }
            }
            (SHORTCUTS, "ShortcutsChanged") => {
                let Ok((session, shortcuts)) = body.deserialize::<(OwnedObjectPath, Shortcuts)>()
                else {
                    return;
                };
                if self.is_bound(session.as_str()) {
                    self.bound_to(session, triggers(&shortcuts));
                }
            }
            (SESSION, "Closed") if self.is_bound(path.as_str()) => {
                log::info!("the desktop ended the shortcuts' session");
                self.bound = None;
                self.say(PortalEvent::Closed);
            }
            _ => {}
        }
    }

    fn is_bound(&self, session: &str) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|(bound, _)| bound.as_str() == session)
    }

    fn bound_to(&mut self, session: OwnedObjectPath, keys: Vec<(HotkeyCommand, String)>) {
        self.bound = Some((session, keys.clone()));
        self.say(PortalEvent::Bound(keys));
    }

    /// The portal's answer to `step`: 0 done, 1 turned down by the user, anything else failed.
    async fn answered(
        &mut self,
        step: Step,
        code: u32,
        mut results: HashMap<String, OwnedVariant>,
    ) {
        match (step, code) {
            (Step::Creating(descriptions), 0) => {
                // A string, though it holds a path: the interface's own documentation.
                let session = results
                    .remove("session_handle")
                    .and_then(|handle| String::try_from(handle).ok())
                    .and_then(|handle| OwnedObjectPath::try_from(handle).ok());
                let Some(session) = session else {
                    log::warn!("the portal made a session and did not name it");
                    self.say(PortalEvent::Failed);
                    return;
                };
                let shortcuts: Vec<(&str, HashMap<&str, Variant<'_>>)> = HotkeyCommand::ALL
                    .into_iter()
                    .zip(&descriptions)
                    .map(|(command, text)| {
                        let text = Variant::from(text.as_str());
                        (command.key(), HashMap::from([("description", text)]))
                    })
                    .collect();
                let options = HashMap::from([("handle_token", Variant::from(self.token()))]);
                let reply = self
                    .call("BindShortcuts", &(&session, shortcuts, "", options))
                    .await;
                let failed = reply.is_err();
                self.asked(reply, Step::Binding(session.clone()));
                if failed {
                    self.close(&session).await;
                }
            }
            (Step::Binding(session), 0) => {
                let keys = results
                    .remove("shortcuts")
                    .and_then(|shortcuts| Shortcuts::try_from(shortcuts).ok())
                    .map(|shortcuts| triggers(&shortcuts))
                    .unwrap_or_default();
                let old = self.bound.take();
                self.bound_to(session, keys);
                if let Some((old, _)) = old {
                    self.close(&old).await;
                }
            }
            (step, code) => {
                if let Step::Binding(session) = step {
                    self.close(&session).await;
                }
                self.say(if code == 1 {
                    PortalEvent::Cancelled
                } else {
                    PortalEvent::Failed
                });
            }
        }
    }

    async fn close(&self, session: &OwnedObjectPath) {
        let _ =
            within(
                self.connection
                    .call_method(Some(PORTAL), session, Some(SESSION), "Close", &()),
            )
            .await;
    }
}

/// The messages `rule` matches.
async fn subscribe(
    connection: &zbus::Connection,
    rule: zbus::match_rule::Builder<'_>,
) -> Result<MessageStream, String> {
    let rule = rule.build().map_err(|err| err.to_string())?;
    within(MessageStream::for_match_rule(
        rule,
        connection,
        std::num::NonZero::new(64),
    ))
    .await
    .map_err(|err| format!("the bus refused the subscription ({err})"))
}

/// `a(sa{sv})`: a shortcut's id and what the portal says of it.
type Shortcuts = Vec<(String, HashMap<String, OwnedVariant>)>;

/// The keys of each of CrossFX's commands that has some.
fn triggers(shortcuts: &Shortcuts) -> Vec<(HotkeyCommand, String)> {
    shortcuts
        .iter()
        .filter_map(|(id, about)| {
            let keys = about
                .get("trigger_description")
                .and_then(|keys| <&str>::try_from(keys).ok())?
                .trim();
            let command = HotkeyCommand::from_key(id)?;
            (!keys.is_empty()).then(|| (command, keys.to_owned()))
        })
        .collect()
}

/// `work`, given up after [`CALL_TIMEOUT`]: zbus has no timeout of its own.
async fn within<T>(work: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    tokio::time::timeout(CALL_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_bus::{Client, PrivateBus};
    use crossbeam_channel::{Receiver, Sender, unbounded};

    const PATIENCE: Duration = Duration::from_secs(10);

    /// What the fake portal was asked.
    #[derive(Debug, PartialEq, Eq)]
    enum Asked {
        Register(String),
        Create,
        /// The ids, with a description each.
        Bind(Vec<(String, String)>),
        Configure,
    }

    fn token(options: &HashMap<String, OwnedVariant>, key: &str) -> String {
        options
            .get(key)
            .and_then(|token| <&str>::try_from(token).ok())
            .expect("a token")
            .to_owned()
    }

    fn path(kind: &str, token: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(format!("{PATH}/{kind}/test/{token}")).expect("a path")
    }

    /// `Response`, as the real portal answers: to the caller alone, and here before the call that
    /// asked has its reply, which is allowed.
    async fn respond(
        connection: &zbus::Connection,
        to: &zbus::message::Header<'_>,
        request: &OwnedObjectPath,
        code: u32,
        results: HashMap<&str, Variant<'_>>,
    ) {
        connection
            .emit_signal(
                to.sender().cloned(),
                request,
                REQUEST,
                "Response",
                &(code, results),
            )
            .await
            .expect("the answer is sent");
    }

    struct FakePortal {
        asked: Sender<Asked>,
        version: u32,
        /// The code `BindShortcuts` is answered with; [`NEVER`] leaves its dialog open.
        answer: u32,
    }

    const NEVER: u32 = u32::MAX;

    #[zbus::interface(name = "org.freedesktop.portal.GlobalShortcuts")]
    impl FakePortal {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            self.version
        }

        async fn create_session(
            &self,
            #[zbus(header)] header: zbus::message::Header<'_>,
            #[zbus(connection)] connection: &zbus::Connection,
            options: HashMap<String, OwnedVariant>,
        ) -> OwnedObjectPath {
            let _ = self.asked.send(Asked::Create);
            let request = path("request", &token(&options, "handle_token"));
            let session = path("session", &token(&options, "session_handle_token"));
            let results = HashMap::from([("session_handle", Variant::from(session.as_str()))]);
            respond(connection, &header, &request, 0, results).await;
            request
        }

        async fn bind_shortcuts(
            &self,
            #[zbus(header)] header: zbus::message::Header<'_>,
            #[zbus(connection)] connection: &zbus::Connection,
            _session: OwnedObjectPath,
            shortcuts: Vec<(String, HashMap<String, OwnedVariant>)>,
            _parent_window: String,
            options: HashMap<String, OwnedVariant>,
        ) -> OwnedObjectPath {
            let request = path("request", &token(&options, "handle_token"));
            let asked = shortcuts
                .iter()
                .map(|(id, about)| (id.clone(), token(about, "description")))
                .collect();
            let _ = self.asked.send(Asked::Bind(asked));
            // The desktop gives the first one a key, and the rest none.
            let given: Vec<(String, HashMap<String, Variant<'_>>)> = shortcuts
                .into_iter()
                .enumerate()
                .map(|(index, (id, _))| {
                    let keys = if index == 0 { "Press Super+P" } else { "" };
                    let about =
                        HashMap::from([("trigger_description".to_owned(), Variant::from(keys))]);
                    (id, about)
                })
                .collect();
            let results = HashMap::from([("shortcuts", Variant::new(given))]);
            if self.answer != NEVER {
                respond(connection, &header, &request, self.answer, results).await;
            }
            request
        }

        fn configure_shortcuts(
            &self,
            _session: OwnedObjectPath,
            _parent_window: String,
            _options: HashMap<String, OwnedVariant>,
        ) {
            let _ = self.asked.send(Asked::Configure);
        }
    }

    struct FakeRegistry(Sender<Asked>);

    #[zbus::interface(name = "org.freedesktop.host.portal.Registry")]
    impl FakeRegistry {
        fn register(&self, app_id: String, _options: HashMap<String, OwnedVariant>) {
            let _ = self.0.send(Asked::Register(app_id));
        }
    }

    fn portal_on(bus: &PrivateBus, version: u32, answer: u32) -> (Client, Receiver<Asked>) {
        let (asked, rx) = unbounded();
        let fake = FakePortal {
            asked: asked.clone(),
            version,
            answer,
        };
        let client = Client::build(
            zbus::connection::Builder::address(bus.address.as_str())
                .name(PORTAL)
                .serve_at(PATH, fake)
                .serve_at(PATH, FakeRegistry(asked)),
        )
        .expect("the portal is on the bus");
        (client, rx)
    }

    fn start(bus: &PrivateBus) -> (Portal, Receiver<PortalEvent>) {
        let (tx, rx) = unbounded();
        (
            Portal::start(PortalBus::Address(bus.address.clone()), tx),
            rx,
        )
    }

    fn descriptions() -> Descriptions {
        HotkeyCommand::ALL.map(|command| format!("<{}>", command.key()))
    }

    fn press(portal: &Client, session: &OwnedObjectPath, id: &str) {
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        portal
            .block_on(portal.connection().emit_signal(
                None::<()>,
                PATH,
                SHORTCUTS,
                "Activated",
                &(session, id, 1_u64, options),
            ))
            .expect("the signal is sent");
    }

    #[test]
    fn the_shortcuts_are_set_up_on_request_and_a_press_names_its_command() {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let (desktop, asked) = portal_on(&bus, 2, 0);
        let (portal, events) = start(&bus);
        assert_eq!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Available(true))
        );
        assert_eq!(
            asked.recv_timeout(PATIENCE),
            Ok(Asked::Register(crossfx_core::identity::APP_ID.to_owned()))
        );
        assert!(
            asked.try_recv().is_err(),
            "no session before it is asked for"
        );

        assert!(portal.set_up(descriptions()));
        let bound = PortalEvent::Bound(vec![(HotkeyCommand::OnOff, "Press Super+P".to_owned())]);
        assert_eq!(events.recv_timeout(PATIENCE), Ok(bound.clone()));
        assert_eq!(asked.recv_timeout(PATIENCE), Ok(Asked::Create));
        let expected = HotkeyCommand::ALL
            .map(|command| (command.key().to_owned(), format!("<{}>", command.key())));
        assert_eq!(
            asked.recv_timeout(PATIENCE),
            Ok(Asked::Bind(expected.to_vec()))
        );

        // Another session's press and an id CrossFX does not have say nothing.
        let session = path("session", "crossfx2");
        press(&desktop, &path("session", "other"), "power");
        press(&desktop, &session, "later");
        press(&desktop, &session, "next_preset");
        assert_eq!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Activated(HotkeyCommand::NextPreset))
        );

        // Asked again, the portal's second version shows its own page.
        assert!(portal.set_up(descriptions()));
        assert_eq!(asked.recv_timeout(PATIENCE), Ok(Asked::Configure));
        assert_eq!(events.recv_timeout(PATIENCE), Ok(bound));

        // The desktop ends the session.
        desktop
            .block_on(desktop.connection().emit_signal(
                None::<()>,
                &session,
                SESSION,
                "Closed",
                &(),
            ))
            .expect("the signal is sent");
        assert_eq!(events.recv_timeout(PATIENCE), Ok(PortalEvent::Closed));
    }

    #[test]
    fn a_dialog_turned_down_and_a_failure_are_told_apart() {
        for (code, expected) in [(1, PortalEvent::Cancelled), (2, PortalEvent::Failed)] {
            let Some(bus) = PrivateBus::start() else {
                return;
            };
            let (_desktop, _asked) = portal_on(&bus, 1, code);
            let (portal, events) = start(&bus);
            assert!(portal.set_up(descriptions()));
            assert_eq!(
                events.recv_timeout(PATIENCE),
                Ok(PortalEvent::Available(true))
            );
            assert_eq!(events.recv_timeout(PATIENCE), Ok(expected));
        }
    }

    #[test]
    fn a_portal_that_restarts_is_told_the_id_and_has_the_shortcuts_bound_again() {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let expect = |events: &Receiver<PortalEvent>, expected: &PortalEvent| {
            assert_eq!(events.recv_timeout(PATIENCE).as_ref(), Ok(expected));
        };
        let bound = PortalEvent::Bound(vec![(HotkeyCommand::OnOff, "Press Super+P".to_owned())]);
        let (desktop, _asked) = portal_on(&bus, 2, 0);
        let (portal, events) = start(&bus);
        expect(&events, &PortalEvent::Available(true));
        assert!(portal.set_up(descriptions()));
        expect(&events, &bound);

        // Bound: bound again by itself, its presses heard.
        desktop.close().expect("the portal goes");
        expect(&events, &PortalEvent::Closed);
        let (desktop, asked) = portal_on(&bus, 2, 0);
        expect(&events, &bound);
        assert_eq!(
            asked.recv_timeout(PATIENCE),
            Ok(Asked::Register(crossfx_core::identity::APP_ID.to_owned()))
        );
        assert_eq!(asked.recv_timeout(PATIENCE), Ok(Asked::Create));
        press(&desktop, &path("session", "crossfx5"), "next_preset");
        expect(&events, &PortalEvent::Activated(HotkeyCommand::NextPreset));
    }

    #[test]
    fn a_portal_that_dies_with_its_dialog_open_can_be_asked_again() {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let (desktop, asked) = portal_on(&bus, 1, NEVER);
        let (portal, events) = start(&bus);
        assert!(portal.set_up(descriptions()));
        for expected in [
            Asked::Register(crossfx_core::identity::APP_ID.to_owned()),
            Asked::Create,
        ] {
            assert_eq!(asked.recv_timeout(PATIENCE), Ok(expected));
        }
        assert!(matches!(asked.recv_timeout(PATIENCE), Ok(Asked::Bind(_))));
        assert_eq!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Available(true))
        );
        desktop.close().expect("the portal goes");
        assert_eq!(events.recv_timeout(PATIENCE), Ok(PortalEvent::Failed));
        // Nobody there to ask, and then a new one.
        assert!(portal.set_up(descriptions()));
        assert_eq!(events.recv_timeout(PATIENCE), Ok(PortalEvent::Failed));
        let (_desktop, _asked) = portal_on(&bus, 1, 0);
        assert!(portal.set_up(descriptions()));
        assert!(matches!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Bound(_))
        ));
    }

    #[test]
    fn a_desktop_without_the_portal_says_so_and_dropping_the_handle_stops_at_once() {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let (portal, events) = start(&bus);
        assert_eq!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Available(false))
        );
        drop(portal);
        let (_desktop, _asked) = portal_on(&bus, 1, 0);
        let (portal, events) = start(&bus);
        assert_eq!(
            events.recv_timeout(PATIENCE),
            Ok(PortalEvent::Available(true))
        );
        let started = std::time::Instant::now();
        drop(portal);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
