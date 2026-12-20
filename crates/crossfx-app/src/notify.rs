//! Desktop notifications.
//!
//! `FxModel` has exactly **one** message slot: `pushMessage` overwrites `message_`/`message_link_`
//! and raises `Event::Notification` (`fxsound/Source/GUI/FxModel.h:170-175`), and the tray view
//! shows it unless notifications are hidden:
//!
//! ```cpp
//! if (!FxController::getInstance().isNotificationsHidden() && model_event == FxModel::Event::Notification)
//!     showNotification();
//! ```
//! `fxsound/Source/GUI/FxSystemTrayView.cpp:64-70`
//!
//! A second message pushed before the first is displayed silently replaces it. That semantic is
//! preserved here by reusing one `replaces_id`, so a new notification takes over the slot the old
//! one occupied instead of stacking (`docs/spec/07-startup-tray.md` §6.5).
//!
//! # What is not ported
//!
//! The shipped build always draws its *own* toast window — `custom_notification_` is hard-coded
//! `true` (`FxSystemTrayView.cpp:32`) — a 216 × (20·lines + 60) rounded panel with a 200 ms fade,
//! positioned next to the tray icon (`FxNotification.cpp`, geometry table in §6.2). None of that
//! survives: a Wayland client cannot position a surface in global coordinates and has no way to
//! learn where its StatusNotifierItem is drawn, and the notification daemon owns the look anyway.
//! The two timings that *are* behaviour rather than decoration — 7 s without a link, 8 s with one
//! (`FxNotification.cpp:185-192`) — are kept as [`TIMEOUT_MS`] and [`TIMEOUT_WITH_LINK_MS`].
//!
//! `SHQueryUserNotificationState`, which suppresses the toast outside
//! `QUNS_ACCEPTS_NOTIFICATIONS` (`FxSystemTrayView.cpp:394-398`), is not reimplemented either: Do
//! Not Disturb is the daemon's job, and every daemon that has one holds back normal and low
//! urgency alike — the analogue of `NIIF_RESPECT_QUIET_TIME` (`:411`).
//!
//! # Urgency, per kind of message
//!
//! 0.4.0 sent everything at `Urgency::Low`, and GNOME Shell never shows a banner for that
//! (`messageTray.js`, `_onNotificationRequestBanner`: `if (notification.urgency === Urgency.LOW)
//! return;`), so on GNOME not even "CrossFX is still running, but this session has no tray icon"
//! was seen. Each message now has a [`Weight`]:
//!
//! | Message | Weight |
//! |---|---|
//! | [`Message::minimised_to_tray`], [`Message::hidden_with_no_tray`], [`Message::window_unavailable`] | [`Weight::Alert`]: where the window went, and how to get it back |
//! | [`Message::output_disconnected`] | [`Weight::Alert`]: the sound moved without being asked to |
//! | [`Message::preset_limit_reached`] | [`Weight::Alert`]: something asked for was refused |
//! | [`Message::power_toggled`] | [`Weight::Alert`]: sent only for a keybind or the command line, where it is the only answer |
//! | [`Message::preset_selected`], [`Message::output_selected`], [`Message::preset_saved`], [`Message::preset_overwritten`], [`Message::preset_deleted`], [`Message::presets_restored`] | [`Weight::Echo`], and [`Weight::Alert`] when no window is up to show the change ([`Message::raised`], [`crate::app::App`]) |
//!
//! # One connection, kept
//!
//! GNOME Shell files a notification under a source per application and watches the bus name of
//! the sender that made the source: when that name leaves the bus, the source and every
//! notification in it are destroyed (`notificationDaemon.js`, `FdoNotificationDaemonSource`,
//! `_onNameVanished`, for any source whose application it knows — ours, through `desktop-entry`).
//! `notify_rust::Notification::show()` opens a D-Bus connection per notification and closes it
//! with the handle, which for a message with no link was at once, so GNOME removed the notice
//! about 7 ms after showing it. `DesktopSink` sends every notification over one connection that
//! stays open while CrossFX runs, so a notice stays in the message list until it is dismissed or
//! CrossFX quits.
//!
//! # Threading
//!
//! Connecting and sending are blocking D-Bus round trips, so they must never happen on the egui
//! thread. [`Notifier`] owns a worker thread and the GUI only ever hands it a [`Message`].
//!
//! zbus 6 has no blocking API. `DesktopSink` runs its connection on a current-thread tokio runtime
//! of its own and blocks the worker on each round trip with `Runtime::block_on`; the thread that
//! follows a clicked notification's link drives the same runtime while it waits, so a click is
//! taken in between two messages too. The runtime is none of the D-Bus service's (`crate::dbus`),
//! the suspend watcher's ([`crate::sleep`]) or ksni's ([`crate::tray`]).
//!
//! Every one of those waits is bounded. Neither zbus nor dbus-daemon times a call out unless told
//! to, and a daemon that takes `Notify` and does not answer — stopped, or hung — kept the worker
//! waiting for as long as it did not, and the way out with it: the notifier waited for the worker
//! on the GUI thread, after the window and the tray had gone but before the control socket and the
//! instance lock had, so the process stayed and turned every new `crossfx` away as "shutting
//! down". Connecting gives up after `CONNECT_TIMEOUT` and `Notify` after `NOTIFY_TIMEOUT`, each at
//! the cost of the notice it was for, and dropping the [`Notifier`] waits `SHUTDOWN_GRACE` at most
//! for what is still queued.
//!
//! # On Windows
//!
//! The messages, their weights and the one slot are the same; what delivers them is a toast
//! (`crate::win::toast`), and everything D-Bus here is Linux's alone.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::future::Future;
#[cfg(target_os = "linux")]
use std::num::NonZeroUsize;
#[cfg(target_os = "linux")]
use std::pin::Pin;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
#[cfg(target_os = "linux")]
use notify_rust::{Hint, Notification, Timeout, Urgency};
#[cfg(target_os = "linux")]
use tokio::runtime::Runtime;
#[cfg(target_os = "linux")]
use zbus::export::futures_core::Stream;

#[cfg(target_os = "linux")]
use crate::tray::APP_ID;
use crossfx_core::i18n::{tr, tr_args};

/// `szInfoTitle` of the shell balloon (`fxsound/Source/GUI/FxSystemTrayView.cpp:413`), and the
/// `app_name` we introduce ourselves to the daemon with.
pub const APP_NAME: &str = crossfx_core::identity::PRODUCT;

/// Auto-hide for a message with no link (`fxsound/Source/GUI/FxNotification.cpp:185-188`).
pub const TIMEOUT_MS: u32 = 7000;
/// Auto-hide for a message that carries a link (`FxNotification.cpp:189-192`).
pub const TIMEOUT_WITH_LINK_MS: u32 = 8000;

/// How long after the first hide-to-tray of a session the "CrossFX in system tray" tip appears
/// (`Timer::callAfterDelay(2000, …)`, `FxController.cpp:920-926`). The scheduling and the
/// once-per-session flag (`minimize_tip_`, `:130`, `:922`) belong to the controller; the constant
/// lives here with the message it delays.
pub const TRAY_HINT_DELAY: Duration = Duration::from_millis(2000);

/// The clickable half of a message. In the original it is an `FxHyperlink` drawn inside the toast;
/// here it becomes the notification's default action, so clicking the body follows it
/// (`docs/spec/07-startup-tray.md` §6.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The link text.
    pub label: String,
    /// An `http`/`https` URL. Anything else is refused when the action fires.
    pub url: String,
}

/// How much a message asks of the desktop: the urgency it is sent with (see the module docs for
/// which message has which).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// Says back a change the user has just made where they can see it made. `Urgency::Low`:
    /// GNOME files it in the message list without a banner; most other daemons show it as before.
    Echo,
    /// Something the user has to see. `Urgency::Normal`, so GNOME shows a banner too — unless Do
    /// Not Disturb is on, which holds it back as it does any other application's.
    Alert,
}

#[cfg(target_os = "linux")]
impl Weight {
    /// The urgency hint it is sent with.
    #[must_use]
    pub const fn urgency(self) -> Urgency {
        match self {
            Self::Echo => Urgency::Low,
            Self::Alert => Urgency::Normal,
        }
    }
}

/// One pushed message — the payload of `FxModel::pushMessage` (`FxModel.h:170-175`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The text. `\r\n` is normalised to `\n` when the notification is built.
    pub body: String,
    pub link: Option<Link>,
    pub weight: Weight,
    /// A click on it brings CrossFX's window up, where the notice it repeats stands (N10's, the
    /// owner's answer of 2026-12-16). Windows only, where the toast's click is CrossFX's to take
    /// (`crate::win::toast::set_window_opener`); elsewhere an ordinary notification. Never with a
    /// [`Self::link`], which a click follows instead.
    pub opens_window: bool,
}

impl Message {
    /// A message that echoes what the user did ([`Weight::Echo`]).
    #[must_use]
    pub fn new(body: impl Into<String>) -> Self {
        Self {
            body: body.into(),
            link: None,
            weight: Weight::Echo,
            opens_window: false,
        }
    }

    /// A message the user has to see ([`Weight::Alert`]).
    #[must_use]
    pub fn alert(body: impl Into<String>) -> Self {
        Self {
            weight: Weight::Alert,
            ..Self::new(body)
        }
    }

    /// The same message, a click on which brings the window up ([`Self::opens_window`]).
    #[must_use]
    pub fn opening_the_window(self) -> Self {
        Self {
            opens_window: true,
            ..self
        }
    }

    /// The same message as a [`Weight::Alert`]: what an echo becomes when there is no window on
    /// screen to show the change it echoes — a preset picked in the tray or by a keybind — and
    /// the notification is all the answer there is.
    #[must_use]
    pub fn raised(self) -> Self {
        Self {
            weight: Weight::Alert,
            ..self
        }
    }

    #[must_use]
    pub fn with_link(
        body: impl Into<String>,
        label: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            body: body.into(),
            link: Some(Link {
                label: label.into(),
                url: url.into(),
            }),
            weight: Weight::Alert,
            opens_window: false,
        }
    }

    /// `expire_timeout` for this message (§6.2).
    #[must_use]
    pub const fn timeout_ms(&self) -> u32 {
        if self.link.is_some() {
            TIMEOUT_WITH_LINK_MS
        } else {
            TIMEOUT_MS
        }
    }

    // ---- the catalogue ---------------------------------------------------------------------
    // Every `pushMessage` call site in the original's tree, in the order
    // `docs/spec/07-startup-tray.md` §6.4 tabulates them, but two. The English `TRANS` keys are
    // reproduced verbatim, and the ones that name the program are read under CrossFX's keys
    // (`crossfx_core::i18n::RENAMED_ORIGINALS`); `Resources/Strings/` is empty in this checkout, so
    // they are the only authoritative strings there are. Not ported: the "what's new" link to the
    // original's website after an update (`FxController.cpp:719`) and the survey on its
    // developers' form (`FxController.cpp:938-960`). CrossFX gathers nothing for the original and
    // sends nobody to its site; the changelog is the bundled one, in Settings ▸ Help.

    /// First hide-to-tray of the session (`FxController.cpp:920-926`), after [`TRAY_HINT_DELAY`].
    ///
    /// This one matters more on Linux than on Windows: a user whose desktop has no
    /// StatusNotifierItem host — GNOME without the AppIndicator extension — has otherwise lost the
    /// app entirely (§6.5).
    #[must_use]
    pub fn minimised_to_tray() -> Self {
        Self::alert(tr("CrossFX in system tray\nClick CrossFX icon to reopen"))
    }

    /// The same moment, on a session that has no tray to hide into.
    ///
    /// A GNOME session without the AppIndicator extension registers no `StatusNotifierWatcher`,
    /// so hiding the window leaves a process with no window, no icon and — until this existed —
    /// nothing said about either. The user's audio keeps being processed by something they can
    /// neither see nor reach.
    ///
    /// English key, like every other string CrossFX added: `tr` falls back to the key, so an
    /// untranslated build reads correctly.
    #[must_use]
    pub fn hidden_with_no_tray() -> Self {
        Self::alert(tr(
            "CrossFX is still running, but this session has no tray icon.\nRun 'crossfx --show' \
             to bring the window back.",
        ))
    }

    /// The window was asked for and could not be opened, and CrossFX stays in the tray instead of
    /// quitting: an instance the session bus started through the systemd user unit, on a desktop
    /// that never gave the systemd user manager its `WAYLAND_DISPLAY` or `DISPLAY`. The audio keeps
    /// being processed; only the window is out of reach, and a notification is the one way left to
    /// say so. It stays out of reach for as long as this instance runs — a process gets one try at
    /// its display connection (winit's event loop) — so the way back is a fresh start from the
    /// desktop. A CrossFX addition.
    #[must_use]
    pub fn window_unavailable() -> Self {
        Self::alert(tr(
            "CrossFX could not open its window and keeps running in the system tray.\nQuit it \
             from the tray and start CrossFX again to open the window.",
        ))
    }

    /// Preset changed with `notify == true` and power on (`FxController.cpp:1099-1102`).
    #[must_use]
    pub fn preset_selected(name: &str) -> Self {
        Self::new(format!("{}{name}", tr("Preset: ")))
    }

    /// Output device changed, optionally naming the preset that came with it
    /// (`FxController.cpp:1120`, `:1132`, `:1158`).
    #[must_use]
    pub fn output_selected(device: &str, preset: Option<&str>) -> Self {
        match preset {
            Some(preset) => Self::new(format!(
                "{}{device}\n{}{preset}",
                tr("Output: "),
                tr("Preset: ")
            )),
            None => Self::new(format!("{}{device}", tr("Output: "))),
        }
    }

    /// The selected output vanished (`FxController.cpp:1170`).
    #[must_use]
    pub fn output_disconnected() -> Self {
        Self::alert(tr("Output Disconnected"))
    }

    /// An existing user preset was overwritten (`FxController.cpp:1221`).
    #[must_use]
    pub fn preset_overwritten(name: &str) -> Self {
        Self::new(tr_args("Changes to preset %s are saved.", &[name]))
    }

    /// A new user preset was saved (`FxController.cpp:1234`).
    #[must_use]
    pub fn preset_saved(name: &str) -> Self {
        Self::new(tr_args("New preset %s is saved.", &[name]))
    }

    /// The user preset count hit `max_user_presets` (`FxController.cpp:1239`; the limit is clamped
    /// to `[10, 120]` at `:194-199`).
    #[must_use]
    pub fn preset_limit_reached() -> Self {
        Self::alert(tr("Reached the limit on new presets."))
    }

    /// A user preset was deleted (`FxController.cpp:1313`).
    #[must_use]
    pub fn preset_deleted(name: &str) -> Self {
        Self::new(tr_args("Preset %s is deleted.", &[name]))
    }

    /// Settings ▸ Reset Presets dropped every unsaved change. The original says "Presets are
    /// restored to factory defaults" (`FxController.cpp:1381`), because its reset deletes the user
    /// presets too; this one keeps them, and says what it did (0.4.0 audit #21).
    #[must_use]
    pub fn presets_restored() -> Self {
        Self::new(tr("Unsaved preset changes discarded"))
    }

    /// Power toggled from a hotkey rather than the tray or the window
    /// (`FxController.cpp:1933`) — on Linux, from a compositor keybinding running
    /// `crossfx --toggle-power`.
    #[must_use]
    pub fn power_toggled(on: bool) -> Self {
        Self::alert(tr_args(
            "CrossFX is %s.",
            &[&tr(if on { "on" } else { "off" })],
        ))
    }
}

/// Build the `org.freedesktop.Notifications` call for a message.
///
/// Pure, so it can be checked without a daemon on the bus. The hint set is
/// `docs/spec/07-startup-tray.md` §6.5's, and each hint has an ancestor in the original:
/// `suppress-sound` is `NIIF_NOSOUND` (`FxSystemTrayView.cpp:411`), and `desktop-entry` is what
/// lets a shell attribute the notification to our window. The urgency is the message's
/// [`Weight`].
#[cfg(target_os = "linux")]
#[must_use]
pub fn build(message: &Message, replaces: Option<u32>) -> Notification {
    let mut notification = Notification::new();
    notification
        .appname(APP_NAME)
        .summary(APP_NAME)
        .body(&message.body.replace("\r\n", "\n"))
        .icon(APP_ID)
        .urgency(message.weight.urgency())
        .hint(Hint::SuppressSound(true))
        .hint(Hint::Category("device".to_owned()))
        .hint(Hint::DesktopEntry(APP_ID.to_owned()))
        .timeout(Timeout::Milliseconds(message.timeout_ms()));

    if let Some(link) = &message.link {
        // `"default"` is the action a click on the body invokes, which is how the in-toast
        // hyperlink behaved.
        notification.action("default", &link.label);
    }
    if let Some(id) = replaces {
        notification.id(id);
    }
    notification.finalize()
}

/// Where a built message goes: on Linux `DesktopSink`, to the notification daemon on the session
/// bus, and on Windows a toast (`crate::win::toast`). Tests substitute their own, so that nothing
/// reaches the desktop.
pub trait Sink: Send + 'static {
    /// Deliver `message`, replacing the notification with id `replaces` if the server still has
    /// it. Returns the id to replace next time, or `None` if delivery failed.
    fn deliver(&mut self, message: &Message, replaces: Option<u32>) -> Option<u32>;
}

#[cfg(target_os = "linux")]
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
#[cfg(target_os = "linux")]
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// How long connecting may take — the handshake, `Hello`, and the subscription to the daemon's
/// signals — before the notice it was for is given up: what the D-Bus service and the suspend
/// watcher allow too ([`crate::dbus`], [`crate::sleep`]). zbus bounds none of it, and a bus that
/// accepts and then says nothing would hold the worker for as long as it does.
#[cfg(target_os = "linux")]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the daemon has to answer `Notify` before the notice is given up: D-Bus's customary
/// reply timeout, libdbus's and GDBus's default, so that a daemon the bus is still starting has as
/// long as any other client gives it. Neither zbus nor dbus-daemon times a call out unless told
/// to, and a daemon that takes the call and does not answer — stopped, or hung — would hold the
/// worker, and every notice queued behind it, for as long as it does not.
#[cfg(target_os = "linux")]
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(25);

/// Delivery over `org.freedesktop.Notifications`, on one connection kept open from the first
/// message to the last (see "One connection, kept" in the module docs).
///
/// [`Sink::deliver`] waits for D-Bus round trips, and so does dropping the sink: both belong on
/// the worker thread, never inside a tokio runtime, where waiting on another runtime panics. Each
/// of `deliver`'s waits is bounded (see "Threading" in the module docs), and one that runs out
/// costs the notice, as any other failure does.
#[cfg(target_os = "linux")]
pub struct DesktopSink {
    /// The bus to connect to: the session's when `None`.
    address: Option<String>,
    kept: Option<Kept>,
    /// The notification whose link a click follows, and the link: the last one delivered, if it
    /// had a link. Shared with the thread that listens for the click.
    link: Arc<Mutex<Option<(u32, String)>>>,
    /// What following a link does: [`open_url`], or a test's recorder.
    open: Opener,
    /// How long connecting may take: [`CONNECT_TIMEOUT`], or a test's shorter one.
    connect_timeout: Duration,
    /// How long the daemon has to answer `Notify`: [`NOTIFY_TIMEOUT`], or a test's shorter one.
    notify_timeout: Duration,
}

/// The kept connection, and the runtime it runs on.
///
/// zbus 6 has no blocking API, so the connection runs on a current-thread tokio runtime made with
/// it, and the worker waits for each round trip with [`Runtime::block_on`]. The thread that
/// follows links drives the same runtime for as long as the connection lasts — tokio lets one
/// thread wait on a current-thread runtime that another one drives — so the socket is read while
/// no message is being sent as well.
#[cfg(target_os = "linux")]
struct Kept {
    /// Declared first, so that it goes before the runtime it runs on.
    connection: zbus::Connection,
    runtime: Arc<Runtime>,
}

/// Follows a link a notification was clicked for.
#[cfg(target_os = "linux")]
type Opener = Arc<dyn Fn(&str) + Send + Sync>;

#[cfg(target_os = "linux")]
impl Default for DesktopSink {
    fn default() -> Self {
        Self {
            address: None,
            kept: None,
            link: Arc::default(),
            open: Arc::new(open_url),
            connect_timeout: CONNECT_TIMEOUT,
            notify_timeout: NOTIFY_TIMEOUT,
        }
    }
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for DesktopSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopSink")
            .field("address", &self.address)
            .field("connected", &self.kept.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "linux")]
impl DesktopSink {
    /// Delivery to the session bus's notification daemon.
    #[must_use]
    pub fn session() -> Self {
        Self::default()
    }

    /// Delivery to the daemon on the bus at `address` — a test's private bus.
    #[must_use]
    pub fn at_address(address: impl Into<String>) -> Self {
        let mut sink = Self::default();
        sink.address = Some(address.into());
        sink
    }

    /// The kept connection, made on the first call. A new one also starts the thread that follows
    /// links; it ends with the connection.
    fn kept(&mut self) -> zbus::Result<&Kept> {
        let kept = match self.kept.take() {
            Some(kept) => kept,
            None => self.connect()?,
        };
        Ok(&*self.kept.insert(kept))
    }

    /// A new connection, on a runtime of its own, and the thread that follows its links.
    fn connect(&self) -> zbus::Result<Kept> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()?,
        );
        let builder = match &self.address {
            Some(address) => zbus::connection::Builder::address(address.as_str()),
            None => zbus::connection::Builder::session(),
        };
        // Built inside the runtime, which is what puts the connection on it.
        let connection = runtime.block_on(within(
            self.connect_timeout,
            "connecting to the bus",
            builder.build(),
        ))?;
        follow_links(
            &runtime,
            &connection,
            self.connect_timeout,
            Arc::clone(&self.link),
            Arc::clone(&self.open),
        );
        Ok(Kept {
            connection,
            runtime,
        })
    }

    /// Close the kept connection, which also ends the thread that follows links on it: its
    /// signal stream holds a clone, so dropping ours alone would leave both behind.
    fn disconnect(&mut self) {
        if let Some(Kept {
            connection,
            runtime,
        }) = self.kept.take()
        {
            let _ = runtime.block_on(connection.close());
        }
    }

    fn send(&mut self, notification: &Notification, replaces: Option<u32>) -> zbus::Result<u32> {
        let limit = self.notify_timeout;
        let kept = self.kept()?;
        // notify-rust's own encoding of its hints, into the `Variant` of the zbus it is built on:
        // the same zbus 6 as this crate's, which is what lets the map go into the call as it is.
        let hints: HashMap<&str, zbus::Variant<'_>> =
            notification.hints.iter().map(Into::into).collect();
        kept.runtime.block_on(within(limit, "Notify", async {
            kept.connection
                .call_method(
                    Some(NOTIFICATIONS),
                    NOTIFICATIONS_PATH,
                    Some(NOTIFICATIONS),
                    "Notify",
                    &(
                        &notification.appname,
                        replaces.unwrap_or(0),
                        &notification.icon,
                        &notification.summary,
                        &notification.body,
                        &notification.actions,
                        hints,
                        i32::from(notification.timeout),
                    ),
                )
                .await?
                .body()
                .deserialize()
        }))
    }
}

/// `work`, given up once `limit` has passed. The error then is the one zbus gives a method call
/// whose own timeout runs out (`connection::Builder::method_timeout`) — an I/O error of kind
/// `TimedOut` — carrying an [`Unanswered`] that says what went unanswered. Only ever awaited
/// inside a runtime, whose timer it is.
#[cfg(target_os = "linux")]
async fn within<T>(
    limit: Duration,
    what: &'static str,
    work: impl Future<Output = zbus::Result<T>>,
) -> zbus::Result<T> {
    tokio::time::timeout(limit, work).await.unwrap_or_else(|_| {
        Err(std::io::Error::new(std::io::ErrorKind::TimedOut, Unanswered { what, limit }).into())
    })
}

/// A wait [`within`] gave up on: nobody answered in time, which says nothing against the
/// connection it was waiting on — unlike a socket's own `ETIMEDOUT`, which [`unanswered`] tells
/// apart from it.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct Unanswered {
    what: &'static str,
    limit: Duration,
}

/// Whether `error` is a wait [`within`] gave up on.
#[cfg(target_os = "linux")]
fn unanswered(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::InputOutput(io)
        if io.get_ref().is_some_and(|inner| inner.is::<Unanswered>()))
}

#[cfg(target_os = "linux")]
impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: no answer in {:?}", self.what, self.limit)
    }
}

#[cfg(target_os = "linux")]
impl std::error::Error for Unanswered {}

#[cfg(target_os = "linux")]
impl Sink for DesktopSink {
    fn deliver(&mut self, message: &Message, replaces: Option<u32>) -> Option<u32> {
        let notification = build(message, replaces);
        let kept = self.kept.is_some();
        let mut sent = self.send(&notification, replaces);
        if kept && sent.as_ref().is_err_and(|e| !unanswered(e)) {
            // The kept connection may be the one that failed — the bus restarted under it — so
            // one more try, on a new one. Not when the daemon only did not answer in time: the
            // call went out, a daemon that catches up would show the notice twice, and one that
            // does not would hold the worker for the whole wait again.
            self.disconnect();
            sent = self.send(&notification, replaces);
        }
        match sent {
            Ok(id) => {
                let link = message.link.as_ref().map(|link| (id, link.url.clone()));
                *self
                    .link
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = link;
                Some(id)
            }
            Err(e) => {
                // A session with no notification daemon is normal on a bare compositor; it is not
                // worth more than a line in the log.
                log::warn!("could not show a notification: {e}");
                self.disconnect();
                None
            }
        }
    }
}

/// The notifications go with the connection, on GNOME, when CrossFX quits: they would otherwise
/// offer to open an application that is not running.
#[cfg(target_os = "linux")]
impl Drop for DesktopSink {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// Listen on `connection` for a click on the notification in `link`, and follow its link. The
/// thread ends when the connection does; until then it is the one driving `runtime`, the
/// connection's. Subscribing is part of connecting, and has as long: `subscribe_within`.
#[cfg(target_os = "linux")]
fn follow_links(
    runtime: &Arc<Runtime>,
    connection: &zbus::Connection,
    subscribe_within: Duration,
    link: Arc<Mutex<Option<(u32, String)>>>,
    open: Opener,
) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(NOTIFICATIONS)
        .path(NOTIFICATIONS_PATH)
        .build();
    let signals = rule.and_then(|rule| {
        runtime.block_on(within(
            subscribe_within,
            "subscribing to the daemon's signals",
            zbus::MessageStream::for_match_rule(rule, connection, NonZeroUsize::new(16)),
        ))
    });
    let mut signals = match signals {
        Ok(signals) => signals,
        Err(e) => {
            log::warn!("notification links will not open: {e}");
            return;
        }
    };
    let driven = Arc::clone(runtime);
    let spawned = thread::Builder::new()
        .name("crossfx-notify-links".to_owned())
        .spawn(move || {
            driven.block_on(async move {
                while let Some(signal) = next_signal(&mut signals).await {
                    let Ok(signal) = signal else { break };
                    let header = signal.header();
                    let member = header.member().map(zbus::names::MemberName::as_str);
                    let mut link = link
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match member {
                        Some("ActionInvoked") => {
                            let Ok((id, _action)) = signal.body().deserialize::<(u32, String)>()
                            else {
                                continue;
                            };
                            if link.as_ref().is_some_and(|(shown, _)| *shown == id)
                                && let Some((_, url)) = link.take()
                            {
                                open(&url);
                            }
                        }
                        Some("NotificationClosed") => {
                            let Ok((id, _reason)) = signal.body().deserialize::<(u32, u32)>()
                            else {
                                continue;
                            };
                            if link.as_ref().is_some_and(|(shown, _)| *shown == id) {
                                *link = None;
                            }
                        }
                        _ => {}
                    }
                }
            });
        });
    if let Err(e) = spawned {
        log::warn!("notification links will not open: {e}");
    }
}

/// The next message on `stream`; `None` once the connection has gone.
#[cfg(target_os = "linux")]
async fn next_signal(stream: &mut zbus::MessageStream) -> Option<zbus::Result<zbus::Message>> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

/// How long dropping the [`Notifier`] waits for the worker to deliver what is still queued. Past
/// it the way out goes on without the worker, which ends on its own or with the process. On Linux
/// the worker's own bounds see to that, `CONNECT_TIMEOUT` and `NOTIFY_TIMEOUT`, unless the
/// instance's exit comes first and closes its connection. On Windows nothing bounds it: showing a
/// toast is a call to the notification platform that waits for as long as the platform takes to
/// answer (`crate::win::toast`), and a worker still in one when the instance exits ends with the
/// process. Without this bound a quitting CrossFX waited for as long as the delivery took — on
/// Linux, for as long as a daemon that had taken `Notify` did not answer — and held the instance
/// lock meanwhile, which turns every new `crossfx` away as "shutting down".
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// The GUI thread's end of the notification path.
///
/// Dropping it closes the queue and waits for the worker, so a message pushed on the way out is
/// still delivered — if that is done within `SHUTDOWN_GRACE`: the daemon has taken it, on Linux,
/// or the toast is shown, on Windows. Past that the way out goes on without it, and leaves the
/// worker to end on its own, or with the process.
pub struct Notifier {
    /// The persisted `hide_notifications` setting (`FxController.cpp:192`, `:2314-2323`), surfaced
    /// as the Settings dialog's "Hide notifications" toggle (`FxSettingsDialog.cpp:339`).
    hidden: bool,
    tx: Option<Sender<Message>>,
    worker: Option<JoinHandle<()>>,
    /// Disconnected once the worker has ended, its sink and the sink's connection gone with it:
    /// what dropping the notifier waits on, with a deadline, where a join has none. Nothing is
    /// ever sent on it.
    done: Receiver<()>,
}

impl Notifier {
    /// A notifier that talks to the session's notification daemon — on Windows, that shows toasts.
    #[must_use]
    pub fn new(hide_notifications: bool) -> Self {
        #[cfg(target_os = "linux")]
        let sink = DesktopSink::session();
        #[cfg(windows)]
        let sink = crate::win::toast::ToastSink::new();
        Self::with_sink(hide_notifications, sink)
    }

    /// A notifier that delivers through `sink`.
    #[must_use]
    pub fn with_sink(hide_notifications: bool, sink: impl Sink) -> Self {
        let (tx, rx) = unbounded();
        let (finished, done) = unbounded();
        let worker = thread::Builder::new()
            .name("crossfx-notify".to_owned())
            .spawn(move || {
                // Dropped last, once the sink has gone and closed its connection.
                let _finished = finished;
                deliver_loop(&rx, sink);
            })
            .ok();
        Self {
            hidden: hide_notifications,
            tx: Some(tx),
            worker,
            done,
        }
    }

    /// Whether notifications are suppressed.
    #[must_use]
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Follow the "Hide notifications" toggle.
    pub const fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Whether a message queued now would be handed to the desktop: notifications are not hidden,
    /// and the worker that delivers them runs.
    #[must_use]
    pub fn reaches_the_desktop(&self) -> bool {
        !self.hidden
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }

    /// Queue a message. Returns `false` when it was dropped because notifications are hidden —
    /// the check at `FxSystemTrayView.cpp:66`, which suppresses the toast entirely rather than
    /// queueing it for later.
    pub fn notify(&self, message: Message) -> bool {
        if self.hidden {
            return false;
        }
        match &self.tx {
            Some(tx) => tx.send(message).is_ok(),
            None => false,
        }
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        self.tx = None;
        let Some(worker) = self.worker.take() else {
            return;
        };
        // Nothing is ever sent: the worker's end going is the whole message.
        if let Err(RecvTimeoutError::Timeout) = self.done.recv_timeout(SHUTDOWN_GRACE) {
            // Dropping the handle lets the thread go.
            log::warn!(
                "a notification is still being delivered after {SHUTDOWN_GRACE:?}; going on \
                 without it"
            );
            return;
        }
        let _ = worker.join();
    }
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier")
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

/// The one-slot loop: every message replaces the previous one's id, so the daemon shows a single
/// CrossFX notification that updates in place.
fn deliver_loop(rx: &Receiver<Message>, mut sink: impl Sink) {
    let mut slot: Option<u32> = None;
    while let Ok(message) = rx.recv() {
        if let Some(id) = sink.deliver(&message, slot) {
            slot = Some(id);
        }
    }
}

/// Open a link a notification was clicked for, with `xdg-open` ([`crate::platform::open_url`]).
///
/// Spawned directly, never through a shell: the original's `URL::launchInDefaultBrowser()`
/// (`FxSystemTrayView.cpp:280-283`) hands the string to the shell, and doing the
/// equivalent here would make any URL that reaches this function a command-injection path. The
/// scheme is checked for the same reason — every caller in the catalogue passes a constant, but
/// [`Message::with_link`] is public.
#[cfg(target_os = "linux")]
fn open_url(url: &str) {
    if let Err(e) = crate::platform::open_url(url) {
        log::warn!("could not open a notification link: {e}");
    }
}

// The D-Bus delivery's: `crate::win::toast` has the toasts' own.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A sink that reports what it was given instead of talking to a daemon, and hands back
    /// increasing ids the way a server would.
    struct Recorder {
        tx: Sender<(Message, Option<u32>)>,
        next_id: u32,
    }

    impl Sink for Recorder {
        fn deliver(&mut self, message: &Message, replaces: Option<u32>) -> Option<u32> {
            let _ = self.tx.send((message.clone(), replaces));
            self.next_id += 1;
            Some(self.next_id)
        }
    }

    fn recording(hidden: bool) -> (Notifier, Receiver<(Message, Option<u32>)>) {
        let (tx, rx) = unbounded();
        (Notifier::with_sink(hidden, Recorder { tx, next_id: 0 }), rx)
    }

    fn next(rx: &Receiver<(Message, Option<u32>)>) -> (Message, Option<u32>) {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the worker should have delivered a message")
    }

    fn hint(notification: &Notification, wanted: &Hint) -> bool {
        notification.hints.contains(wanted)
    }

    #[test]
    fn a_plain_message_becomes_a_silent_notification_at_its_weight_s_urgency() {
        let notification = build(&Message::preset_selected("Bass Booster"), None);

        assert_eq!(notification.appname, APP_NAME);
        assert_eq!(
            notification.summary, APP_NAME,
            "matches szInfoTitle at :413"
        );
        assert_eq!(notification.body, "Preset: Bass Booster");
        assert_eq!(notification.icon, APP_ID);
        assert_eq!(notification.timeout, Timeout::Milliseconds(TIMEOUT_MS));
        assert!(hint(&notification, &Hint::Urgency(Urgency::Low)), "an echo");
        assert!(hint(&notification, &Hint::SuppressSound(true)));
        assert!(hint(&notification, &Hint::Category("device".to_owned())));
        assert!(hint(&notification, &Hint::DesktopEntry(APP_ID.to_owned())));
        assert!(notification.actions.is_empty());
    }

    #[test]
    fn a_message_with_a_link_gets_the_longer_timeout_and_a_default_action() {
        // 8000 ms rather than 7000 (`FxNotification.cpp:185-192`).
        let message = Message::with_link("A page to read.", "Read it.", "https://example.org/");
        let notification = build(&message, None);
        assert_eq!(
            notification.timeout,
            Timeout::Milliseconds(TIMEOUT_WITH_LINK_MS)
        );
        assert_eq!(
            notification.actions,
            vec!["default".to_owned(), "Read it.".to_owned()],
            "the id must be `default` so a click on the body follows the link"
        );
    }

    #[test]
    fn windows_line_endings_are_normalised_for_the_daemon() {
        let notification = build(&Message::minimised_to_tray(), None);
        assert_eq!(
            notification.body,
            "CrossFX in system tray\nClick CrossFX icon to reopen"
        );
        assert!(!notification.body.contains('\r'));
        // The original's own texts break lines with `\r\n`, which the daemon would show as is.
        let crlf = build(&Message::new("Two\r\nlines"), None);
        assert_eq!(crlf.body, "Two\nlines");
    }

    #[test]
    fn an_id_to_replace_is_carried_into_the_call() {
        // `Notification::id` is write-only in notify-rust — the field is `pub(crate)`
        // (`notify-rust-4.19.0/src/notification.rs:121`) and `.id()` is the setter — so the derived
        // `Debug` is the only way to see what was stored.
        let replacing = format!("{:?}", build(&Message::output_disconnected(), Some(42)));
        assert!(replacing.contains("id: Some(42)"), "{replacing}");
        let fresh = format!("{:?}", build(&Message::output_disconnected(), None));
        assert!(fresh.contains("id: None"), "{fresh}");
    }

    #[test]
    fn the_catalogue_reproduces_the_windows_strings() {
        assert_eq!(Message::preset_selected("Rock").body, "Preset: Rock");
        assert_eq!(
            Message::output_selected("Speakers", None).body,
            "Output: Speakers"
        );
        assert_eq!(
            Message::output_selected("Speakers", Some("Rock")).body,
            "Output: Speakers\nPreset: Rock"
        );
        assert_eq!(Message::output_disconnected().body, "Output Disconnected");
        assert_eq!(
            Message::preset_overwritten("Rock").body,
            "Changes to preset Rock are saved."
        );
        assert_eq!(
            Message::preset_saved("Rock").body,
            "New preset Rock is saved."
        );
        assert_eq!(
            Message::preset_limit_reached().body,
            "Reached the limit on new presets."
        );
        assert_eq!(
            Message::preset_deleted("Rock").body,
            "Preset Rock is deleted."
        );
        assert_eq!(
            Message::presets_restored().body,
            "Unsaved preset changes discarded"
        );
        assert_eq!(Message::power_toggled(true).body, "CrossFX is on.");
        assert_eq!(Message::power_toggled(false).body, "CrossFX is off.");
    }

    #[test]
    fn no_message_sends_anyone_to_the_upstream_website_or_its_survey() {
        // The original's "what's new" link and its survey went to its developers' site and form.
        // CrossFX gathers nothing for the original, so no message in the catalogue carries a
        // link, and this file names neither address (the review of the original's changes, §8).
        for message in [
            Message::minimised_to_tray(),
            Message::hidden_with_no_tray(),
            Message::preset_selected("Rock"),
            Message::output_selected("Speakers", Some("Rock")),
            Message::output_disconnected(),
            Message::preset_overwritten("Rock"),
            Message::preset_saved("Rock"),
            Message::preset_limit_reached(),
            Message::preset_deleted("Rock"),
            Message::presets_restored(),
            Message::power_toggled(true),
        ] {
            assert!(message.link.is_none(), "{message:?}");
        }
        let source = include_str!("notify.rs");
        for host in [concat!("fxsound", ".com"), concat!("forms", ".gle")] {
            assert!(!source.contains(host), "notify.rs names {host}");
        }
    }

    #[test]
    fn hiding_notifications_drops_them_instead_of_queueing_them() {
        // `FxSystemTrayView.cpp:64-70` never reaches `showNotification()` at all.
        let (mut notifier, rx) = recording(true);
        assert!(notifier.is_hidden());
        assert!(!notifier.notify(Message::preset_selected("Rock")));
        assert!(rx.try_recv().is_err());

        notifier.set_hidden(false);
        assert!(notifier.notify(Message::preset_selected("Rock")));
        assert_eq!(next(&rx).0, Message::preset_selected("Rock"));
    }

    #[test]
    fn each_message_replaces_the_one_before_it_in_the_single_slot() {
        // `FxModel::pushMessage` overwrites the slot (`FxModel.h:170-175`); on Linux that is the
        // `replaces_id` argument.
        let (notifier, rx) = recording(false);
        notifier.notify(Message::preset_selected("Rock"));
        notifier.notify(Message::preset_selected("Jazz"));
        notifier.notify(Message::output_disconnected());

        let (first, replaces) = next(&rx);
        assert_eq!(first, Message::preset_selected("Rock"));
        assert_eq!(replaces, None, "there is nothing to replace yet");

        let (second, replaces) = next(&rx);
        assert_eq!(second, Message::preset_selected("Jazz"));
        assert_eq!(replaces, Some(1));

        let (third, replaces) = next(&rx);
        assert_eq!(third, Message::output_disconnected());
        assert_eq!(replaces, Some(2));
    }

    #[test]
    fn dropping_the_notifier_flushes_what_is_still_queued() {
        let (notifier, rx) = recording(false);
        notifier.notify(Message::presets_restored());
        drop(notifier);

        let deadline = Instant::now() + Duration::from_secs(5);
        let delivered = loop {
            if let Ok(delivered) = rx.try_recv() {
                break delivered;
            }
            assert!(Instant::now() < deadline, "the queued message was lost");
        };
        assert_eq!(delivered.0, Message::presets_restored());
    }

    /// A sink that takes a message and does not come back until the test lets it go: a daemon
    /// that never answers, whatever bounds the real sink keeps.
    struct Stuck {
        taken: Sender<()>,
        /// Nothing is ever sent on it: the test dropping its end is what lets the sink go.
        held: Receiver<()>,
    }

    impl Sink for Stuck {
        fn deliver(&mut self, _message: &Message, _replaces: Option<u32>) -> Option<u32> {
            let _ = self.taken.send(());
            let _ = self.held.recv();
            None
        }
    }

    #[test]
    fn a_notice_the_desktop_never_takes_does_not_hold_up_the_way_out() {
        // The notifier goes on the GUI thread on the way out, before the control socket and the
        // instance lock do: waiting for a worker stuck on a daemon that never answered kept the
        // process, and the lock, for good.
        let (taken_tx, taken) = unbounded();
        let (release, held) = unbounded::<()>();
        let notifier = Notifier::with_sink(
            false,
            Stuck {
                taken: taken_tx,
                held,
            },
        );
        assert!(notifier.notify(Message::output_disconnected()));
        assert!(notifier.notify(Message::presets_restored()));
        taken
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker took the first message");

        let started = Instant::now();
        drop(notifier);
        let waited = started.elapsed();
        assert!(
            waited >= SHUTDOWN_GRACE,
            "the queue was given up early: {waited:?}"
        );
        assert!(
            waited < SHUTDOWN_GRACE + Duration::from_secs(1),
            "{waited:?}"
        );

        // Let go, the worker delivers what is left and ends, its sink with it.
        drop(release);
        assert_eq!(
            taken.recv_timeout(Duration::from_secs(5)),
            Ok(()),
            "the message queued behind the first"
        );
        assert_eq!(
            taken.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected),
            "the worker outlived the queue"
        );
    }

    #[test]
    fn a_wait_given_up_on_is_told_apart_from_a_connection_that_failed() {
        // `deliver` tries a failed notice once more on a new connection, but not one the daemon
        // only did not answer in time, which would cost the whole wait again.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a runtime");
        let given_up = runtime
            .block_on(within(
                Duration::from_millis(10),
                "Notify",
                std::future::pending::<zbus::Result<u32>>(),
            ))
            .expect_err("nothing answered");
        assert!(unanswered(&given_up), "{given_up}");
        assert!(
            given_up.to_string().contains("Notify: no answer in 10ms"),
            "{given_up}"
        );
        // A socket's own timeout is the connection failing, as any other I/O error is.
        let socket = zbus::Error::from(std::io::Error::from(std::io::ErrorKind::TimedOut));
        assert!(!unanswered(&socket), "{socket}");
        assert!(!unanswered(&zbus::Error::NameTaken));
    }

    #[test]
    fn a_link_that_is_not_http_is_refused_rather_than_handed_to_a_process() {
        // `open_url` must not become a way to run a program; there is nothing to assert but the
        // absence of a spawn, so this only pins that the guard exists and does not panic.
        open_url("file:///etc/passwd");
        open_url("x-scheme-handler/evil");
    }

    #[test]
    fn what_the_user_has_to_see_is_an_alert_and_the_rest_an_echo() {
        // GNOME Shell shows no banner for low urgency, so an alert is what a user sees there.
        for message in [
            Message::minimised_to_tray(),
            Message::hidden_with_no_tray(),
            Message::window_unavailable(),
            Message::output_disconnected(),
            Message::preset_limit_reached(),
            Message::power_toggled(true),
            Message::power_toggled(false),
        ] {
            assert_eq!(message.weight, Weight::Alert, "{message:?}");
            assert!(
                hint(&build(&message, None), &Hint::Urgency(Urgency::Normal)),
                "{message:?}"
            );
        }
        for message in [
            Message::preset_selected("Rock"),
            Message::output_selected("Speakers", Some("Rock")),
            Message::preset_overwritten("Rock"),
            Message::preset_saved("Rock"),
            Message::preset_deleted("Rock"),
            Message::presets_restored(),
        ] {
            assert_eq!(message.weight, Weight::Echo, "{message:?}");
            assert!(
                hint(&build(&message, None), &Hint::Urgency(Urgency::Low)),
                "{message:?}"
            );
            let raised = message.clone().raised();
            assert_eq!(raised.weight, Weight::Alert);
            assert_eq!(
                raised.body, message.body,
                "raising changes the urgency alone"
            );
        }
    }

    /// What the notification daemon on a test's private bus was sent: the sender's unique name,
    /// the id to replace, and the urgency byte.
    type Received = (String, u32, u8);

    /// A notification daemon that records each call and answers with a new id, or the one it was
    /// asked to replace.
    struct Daemon {
        tx: Sender<Received>,
        next_id: std::sync::atomic::AtomicU32,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Daemon {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            #[zbus(header)] header: zbus::message::Header<'_>,
            _app_name: String,
            replaces_id: u32,
            _app_icon: String,
            _summary: String,
            _body: String,
            _actions: Vec<String>,
            hints: HashMap<String, zbus::OwnedVariant>,
            _expire_timeout: i32,
        ) -> u32 {
            let sender = header.sender().map(ToString::to_string).unwrap_or_default();
            let urgency = hints
                .get("urgency")
                .and_then(|value| u8::try_from(value).ok())
                .unwrap_or(u8::MAX);
            let _ = self.tx.send((sender, replaces_id, urgency));
            if replaces_id == 0 {
                self.next_id
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1
            } else {
                replaces_id
            }
        }
    }

    #[test]
    fn every_notification_comes_from_one_connection_that_stays_until_the_notifier_goes() {
        // GNOME Shell destroys an application's notifications when the sender that made their
        // source leaves the bus; 0.4.0 opened a connection per notification and closed it at
        // once, and GNOME took the notice down about 7 ms after showing it.
        let Some(bus) = crate::private_bus::PrivateBus::start() else {
            return;
        };
        let (tx, rx) = unbounded();
        let _daemon = daemon_on(&bus, tx);
        let client = bus.client();

        let notifier = Notifier::with_sink(false, DesktopSink::at_address(bus.address.clone()));
        let received = |rx: &Receiver<Received>| {
            rx.recv_timeout(Duration::from_secs(10))
                .expect("the daemon was called")
        };
        assert!(notifier.notify(Message::hidden_with_no_tray()));
        let (first, replaces, urgency) = received(&rx);
        assert_eq!(replaces, 0);
        assert_eq!(urgency, 1, "an alert is sent at normal urgency");
        assert!(notifier.notify(Message::preset_selected("Rock")));
        let (second, replaces, urgency) = received(&rx);
        assert_eq!(second, first, "a second connection for the second notice");
        assert_eq!(replaces, 1, "it takes the first one's slot");
        assert_eq!(urgency, 0, "an echo is sent at low urgency");

        // Long after the last notice, its sender is still there to keep it in the list.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            bus.has_owner(&client, &first),
            "the sender left the bus after sending"
        );

        drop(notifier);
        let deadline = Instant::now() + Duration::from_secs(10);
        while bus.has_owner(&client, &first) {
            assert!(
                Instant::now() < deadline,
                "the connection outlived the notifier"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn with_no_daemon_on_the_bus_a_notice_is_lost_and_the_next_one_still_goes() {
        let Some(bus) = crate::private_bus::PrivateBus::start() else {
            return;
        };
        let mut sink = DesktopSink::at_address(bus.address.clone());
        assert_eq!(sink.deliver(&Message::output_disconnected(), None), None);

        let (tx, rx) = unbounded();
        let _daemon = daemon_on(&bus, tx);
        assert_eq!(sink.deliver(&Message::output_disconnected(), None), Some(1));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn a_bus_that_never_answers_does_not_hold_up_the_way_out() {
        // A socket that accepts and then says nothing: the handshake waits for an answer, and the
        // worker with it, for the whole `CONNECT_TIMEOUT` — far longer than the way out waits.
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("silent-bus");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        let notifier = Notifier::with_sink(
            false,
            DesktopSink::at_address(format!("unix:path={}", path.display())),
        );
        assert!(notifier.notify(Message::output_disconnected()));
        let (_silent, _) = listener.accept().expect("the worker connects");
        let started = Instant::now();
        drop(notifier);
        assert!(
            started.elapsed() < SHUTDOWN_GRACE + Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_bus_that_never_answers_costs_the_notice_and_not_the_worker() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("silent-bus");
        let _listener = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        let mut sink = DesktopSink::at_address(format!("unix:path={}", path.display()));
        sink.connect_timeout = Duration::from_millis(300);
        let started = Instant::now();
        assert_eq!(sink.deliver(&Message::output_disconnected(), None), None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    /// A notification daemon that answers the first `Notify` it is sent and none after it: one
    /// that has stopped, or hung, while CrossFX's connection is kept.
    struct Stops {
        calls: Sender<u32>,
        answered: std::sync::atomic::AtomicBool,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Stops {
        #[allow(clippy::too_many_arguments)]
        async fn notify(
            &self,
            _app_name: String,
            replaces_id: u32,
            _app_icon: String,
            _summary: String,
            _body: String,
            _actions: Vec<String>,
            _hints: HashMap<String, zbus::OwnedVariant>,
            _expire_timeout: i32,
        ) -> u32 {
            let _ = self.calls.send(replaces_id);
            if self
                .answered
                .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                std::future::pending::<()>().await;
            }
            1
        }
    }

    #[test]
    fn a_daemon_that_stops_answering_costs_one_notice_and_is_asked_for_it_once() {
        let Some(bus) = crate::private_bus::PrivateBus::start() else {
            return;
        };
        let (tx, calls) = unbounded();
        let _daemon = crate::private_bus::Client::build(
            zbus::connection::Builder::address(bus.address.as_str())
                .name("org.freedesktop.Notifications")
                .serve_at(
                    "/org/freedesktop/Notifications",
                    Stops {
                        calls: tx,
                        answered: std::sync::atomic::AtomicBool::new(false),
                    },
                ),
        )
        .expect("the daemon is on the bus");
        let called = || {
            calls
                .recv_timeout(Duration::from_secs(10))
                .expect("the daemon was called")
        };
        let mut sink = DesktopSink::at_address(bus.address.clone());
        assert_eq!(sink.deliver(&Message::output_disconnected(), None), Some(1));
        assert_eq!(called(), 0);

        // From here on the daemon does not answer; the test waits less for it than a real one is
        // waited for.
        sink.notify_timeout = Duration::from_millis(500);
        let started = Instant::now();
        assert_eq!(sink.deliver(&Message::presets_restored(), Some(1)), None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(called(), 1, "the second notice was asked for");
        // It was asked for on the kept connection, where a failure is tried once more on a new
        // one — but not a wait given up on: the call went out, and a daemon that caught up would
        // show the notice twice.
        assert_eq!(
            calls.recv_timeout(Duration::from_millis(300)),
            Err(RecvTimeoutError::Timeout),
            "the notice was asked for again on a new connection"
        );
    }

    /// The daemon of [`Daemon`] on `bus`, as a connection the test can signal from.
    fn daemon_on(
        bus: &crate::private_bus::PrivateBus,
        tx: Sender<Received>,
    ) -> crate::private_bus::Client {
        crate::private_bus::Client::build(
            zbus::connection::Builder::address(bus.address.as_str())
                .name("org.freedesktop.Notifications")
                .serve_at(
                    "/org/freedesktop/Notifications",
                    Daemon {
                        tx,
                        next_id: std::sync::atomic::AtomicU32::new(0),
                    },
                ),
        )
        .expect("the daemon is on the bus")
    }

    #[test]
    fn a_click_follows_the_link_of_the_notice_shown_and_of_no_notice_before_it() {
        let Some(bus) = crate::private_bus::PrivateBus::start() else {
            return;
        };
        let (tx, rx) = unbounded();
        let daemon = daemon_on(&bus, tx);
        let (opened_tx, opened) = unbounded::<String>();
        let mut sink = DesktopSink::at_address(bus.address.clone());
        sink.open = Arc::new(move |url: &str| {
            let _ = opened_tx.send(url.to_owned());
        });
        let emit = |member: &str, body: &(u32, &str)| {
            daemon
                .block_on(daemon.connection().emit_signal(
                    None::<&str>,
                    NOTIFICATIONS_PATH,
                    NOTIFICATIONS,
                    member,
                    body,
                ))
                .expect("the signal is sent");
        };
        let click = |id: u32| emit("ActionInvoked", &(id, "default"));
        let closed = |id: u32| {
            daemon
                .block_on(daemon.connection().emit_signal(
                    None::<&str>,
                    NOTIFICATIONS_PATH,
                    NOTIFICATIONS,
                    "NotificationClosed",
                    &(id, 2_u32),
                ))
                .expect("the signal is sent");
        };
        let next_opened = || {
            opened
                .recv_timeout(Duration::from_secs(10))
                .expect("a link was followed")
        };
        let link = |url: &str| Message::with_link("Read it.", "Open", url);
        // The signals are handled on the listener's thread, and the daemon hands out the same id
        // for every notice in the slot, so a click still queued when the next notice takes the
        // slot would follow the next notice's link. A fence waits until the listener has handled
        // every signal sent so far: a notice with an id of its own is clicked, and signals are
        // handled in order, so a link opened by an earlier click would come before the fence's.
        let fence = |sink: &mut DesktopSink, slot: u32| {
            let id = sink
                .deliver(&link("https://example.org/fence"), None)
                .expect("delivered");
            assert_ne!(id, slot, "a notice of its own has an id of its own");
            click(id);
            assert_eq!(next_opened(), "https://example.org/fence");
        };

        let id = sink
            .deliver(&link("https://example.org/one"), None)
            .expect("delivered");
        click(id);
        assert_eq!(next_opened(), "https://example.org/one");

        // A notice without a link took the slot: a click on it follows nothing.
        let id = sink
            .deliver(&Message::presets_restored(), Some(id))
            .expect("delivered");
        click(id);
        fence(&mut sink, id);

        // A notice closed before the click follows nothing either. The fence's own notice must
        // wait until the listener has seen the close, or a late close would pass for the fence's.
        let id = sink
            .deliver(&link("https://example.org/two"), Some(id))
            .expect("delivered");
        closed(id);
        click(id);
        let deadline = Instant::now() + Duration::from_secs(10);
        while sink
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            assert!(Instant::now() < deadline, "the close was not seen");
            std::thread::sleep(Duration::from_millis(5));
        }
        fence(&mut sink, id);

        let id = sink
            .deliver(&link("https://example.org/three"), Some(id))
            .expect("delivered");
        click(id);
        assert_eq!(next_opened(), "https://example.org/three");
        assert_eq!(rx.len(), 6, "six notices, six calls");
    }
}
