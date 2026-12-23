//! The USB/IP server: a socket on the loopback interface, a thread that reads what the host sends,
//! and a thread that answers the isochronous transfers when their time has come.
//!
//! One microphone, one connection. The server listens from [`Server::start`] until the first
//! import it grants, and then closes the listening socket: a second client finds no one there. A
//! peer that is not the host controller is let go without an answer and does not use up the one
//! chance ([`PeerPolicy`]).
//!
//! The device, the source and the sending half of the connection are behind one lock, held from the
//! change of the device's state until its answer has been handed to the socket: see
//! [`crate::device`] on why.

use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::clock::{Clock, Hns, MILLISECOND, StartFrame};
use crate::descriptors::Identity;
use crate::device::{Answered, Control, Device, Queued};
use crate::proto::{self, BUS_ID, Command, HEADER, ImportStatus, OP_HEADER, Operation, Setup};
use crate::source::FrameSource;

/// How long before a transfer's time the pacing thread stops sleeping and starts spinning: past
/// what the fine timer oversleeps by.
const SPIN: Hns = MILLISECOND / 5;
/// How long a peer has for its whole handshake.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// How long the host may leave an answer unread. The kernel takes it at once.
const SEND: Duration = Duration::from_secs(2);
/// How often the listening thread looks whether it is to stop.
const POLL: Duration = Duration::from_millis(10);

/// Who may import the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerPolicy {
    /// The kernel alone: the driver opens its connection from the System process, whose sockets no
    /// program can have. Off Windows there is no such peer, and no one is let in.
    #[default]
    Kernel,
    /// Any program on this machine: for the tests, and for a driver of whose connection the owner
    /// turns out to be another.
    Loopback,
}

/// What a server serves, and to whom.
#[derive(Debug, Clone)]
pub struct Config {
    pub identity: Identity,
    pub start_frame: StartFrame,
    pub peer: PeerPolicy,
}

/// Something that happened, for the probe's journal.
#[derive(Debug, Clone)]
pub enum Event {
    /// A peer that was let go, and why.
    Refused { peer: SocketAddr, reason: String },
    /// The host has the device; the peer's process, where that is known.
    Imported { process: Option<u32> },
    /// A request to the control endpoint, or a stalled one to another.
    Control {
        at: Hns,
        setup: Setup,
        outcome: Control,
        /// The microphone's alternate setting after it.
        setting: u8,
    },
    /// An isochronous transfer came in.
    Queued {
        at: Hns,
        seqnum: u32,
        packets: usize,
        length: usize,
        requested: i32,
        outcome: Queued,
    },
    /// One was answered; `sent` is when the socket had taken the answer.
    Answered { answered: Answered, sent: Hns },
    /// One was cancelled; `waiting` when that came in time.
    Unlinked { at: Hns, victim: u32, waiting: bool },
    /// The connection is over, by the reason given.
    Closed { reason: String },
}

/// Is told what happens.
///
/// Called with the device's lock held, for transfers on the pacing thread: an implementation
/// neither blocks nor takes its time.
pub trait Observer: Send + Sync {
    fn event(&self, event: Event);
}

/// Nobody is watching.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unobserved;

impl Observer for Unobserved {
    fn event(&self, _: Event) {}
}

/// What both threads work on.
struct Link {
    device: Device,
    source: Box<dyn FrameSource>,
    /// What the source was last told.
    streaming: bool,
    /// The sending half, from the import on.
    stream: Option<TcpStream>,
    /// Answers are built here.
    out: Vec<u8>,
}

impl Link {
    /// Send what is in `out`, in one write.
    fn send(&mut self) -> io::Result<()> {
        let stream = self.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let sent = stream.write_all(&self.out);
        self.out.clear();
        sent
    }

    /// Pass the microphone's opening or closing on to the source.
    fn tell_source(&mut self) {
        let streaming = self.device.streaming();
        if streaming != self.streaming {
            self.streaming = streaming;
            self.source.streaming(streaming);
        }
    }
}

struct Shared {
    link: Mutex<Link>,
    clock: Arc<dyn Clock>,
    observer: Arc<dyn Observer>,
    alarm: Alarm,
    stopping: AtomicBool,
    /// The connection is over, or there will be none.
    ended: AtomicBool,
    imported: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A server under way. Dropped, it closes the connection and ends its threads.
pub struct Server {
    shared: Arc<Shared>,
    port: u16,
    reader: Option<JoinHandle<()>>,
}

impl Server {
    /// Listen on 127.0.0.1, on a port the system picks, for the host's one import.
    ///
    /// # Errors
    /// When the socket, the timer or the thread cannot be had.
    pub fn start(
        config: &Config,
        source: Box<dyn FrameSource>,
        clock: Arc<dyn Clock>,
        observer: Arc<dyn Observer>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        // So that the thread can be told to stop: `accept` has no other end.
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            link: Mutex::new(Link {
                device: Device::new(&config.identity, config.start_frame),
                source,
                streaming: false,
                stream: None,
                // Past the longest answer a host's ordinary transfers get.
                out: Vec::with_capacity(16 * 1024),
            }),
            clock,
            observer,
            alarm: Alarm::new()?,
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            imported: AtomicBool::new(false),
        });
        let reader = std::thread::Builder::new()
            .name("usbmic-read".into())
            .spawn({
                let shared = Arc::clone(&shared);
                let policy = config.peer;
                move || {
                    serve(&shared, listener, policy);
                    shared.ended.store(true, Ordering::Release);
                }
            })?;
        Ok(Self {
            shared,
            port,
            reader: Some(reader),
        })
    }

    /// The port the host is to connect to.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Whether the host has imported the device.
    #[must_use]
    pub fn imported(&self) -> bool {
        self.shared.imported.load(Ordering::Acquire)
    }

    /// Whether the connection is over: nothing more will come of this server.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    /// Close the connection and end the threads.
    pub fn stop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        self.shared.alarm.ring();
        if let Some(stream) = &self.shared.lock().stream {
            // Ends the reading thread's `read`.
            hang_up(stream);
        }
        if let Some(reader) = self.reader.take()
            && reader.join().is_err()
        {
            log::error!("the USB microphone's server thread panicked");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The reading thread: wait for the host, then do what it says until one of the two has enough.
fn serve(shared: &Arc<Shared>, listener: TcpListener, policy: PeerPolicy) {
    let Some(stream) = wait_for_host(shared, &listener, policy) else {
        return;
    };
    // The one chance is taken.
    drop(listener);
    let reason = match converse(shared, stream) {
        _ if shared.stopping.load(Ordering::Acquire) => "stopped".to_owned(),
        Ok(()) => "the host closed the connection".to_owned(),
        Err(error) => error.to_string(),
    };
    {
        let mut link = shared.lock();
        if let Some(stream) = link.stream.take() {
            hang_up(&stream);
        }
        if std::mem::take(&mut link.streaming) {
            link.source.streaming(false);
        }
    }
    log::info!("USB microphone: {reason}");
    shared.observer.event(Event::Closed { reason });
}

fn wait_for_host(shared: &Shared, listener: &TcpListener, policy: PeerPolicy) -> Option<TcpStream> {
    while !shared.stopping.load(Ordering::Acquire) {
        let (stream, peer) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(error) => {
                if error.kind() != io::ErrorKind::WouldBlock {
                    log::warn!("USB microphone: accept: {error}");
                }
                std::thread::sleep(POLL);
                continue;
            }
        };
        match admit(shared, &stream, peer, policy) {
            Ok(()) => return Some(stream),
            Err(refusal) => {
                let reason = refusal.to_string();
                log::warn!("USB microphone: {peer} let go: {reason}");
                shared.observer.event(Event::Refused { peer, reason });
            }
        }
    }
    None
}

/// Whether a peer is who the policy asks for, by where it comes from; its process if that is
/// known.
fn identify(
    peer: SocketAddr,
    local: SocketAddr,
    policy: PeerPolicy,
) -> Result<Option<u32>, io::Error> {
    // The socket is bound to 127.0.0.1, which nothing outside can reach; the rest of 127/8 can.
    let (SocketAddr::V4(peer), SocketAddr::V4(local)) = (peer, local) else {
        return Err(io::Error::other("not an IPv4 peer"));
    };
    if *peer.ip() != Ipv4Addr::LOCALHOST {
        return Err(io::Error::other("not 127.0.0.1"));
    }
    let process = peer_process(peer, local);
    let known = || process.map_or_else(|| "unknown".to_owned(), |id| id.to_string());
    match policy {
        PeerPolicy::Loopback => Ok(process),
        PeerPolicy::Kernel if process == Some(SYSTEM_PROCESS) => Ok(process),
        PeerPolicy::Kernel => Err(io::Error::other(format!(
            "process {} is not the kernel",
            known()
        ))),
    }
}

/// The handshake with a peer: returns once the device is the host's.
fn admit(
    shared: &Shared,
    stream: &TcpStream,
    peer: SocketAddr,
    policy: PeerPolicy,
) -> io::Result<()> {
    let process = identify(peer, stream.local_addr()?, policy)?;
    // An accepted socket takes after the listening one on Windows.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(SEND))?;
    let deadline = Instant::now() + HANDSHAKE;
    let mut header = [0; OP_HEADER];
    read_by(shared, stream, &mut header, deadline)?;
    let operation = Operation::parse(&header).map_err(io::Error::other)?;
    let mut answer = Vec::with_capacity(OP_HEADER + proto::DEVICE_RECORD);
    if operation == Operation::DeviceList {
        proto::empty_device_list(&mut answer);
        (&*stream).write_all(&answer)?;
        return Err(io::Error::other("asked for the device list"));
    }
    let mut bus_id = [0; BUS_ID];
    read_by(shared, stream, &mut bus_id, deadline)?;
    if !proto::is_exported(&bus_id) {
        proto::import_refused(&mut answer, ImportStatus::NoDevice);
        (&*stream).write_all(&answer)?;
        return Err(io::Error::other("asked for another bus id"));
    }
    stream.set_read_timeout(None)?;
    let sending = stream.try_clone()?;
    let mut link = shared.lock();
    // Under the lock: `Server::stop` either finds the stream to shut down, or is seen here.
    if shared.stopping.load(Ordering::Acquire) {
        return Err(io::Error::other("stopping"));
    }
    proto::import_granted(&mut answer, link.device.record());
    link.out.extend_from_slice(&answer);
    link.stream = Some(sending);
    if let Err(error) = link.send() {
        link.stream = None;
        return Err(error);
    }
    shared.imported.store(true, Ordering::Release);
    shared.observer.event(Event::Imported { process });
    Ok(())
}

/// Read all of `bytes` by the deadline, however thinly the peer spreads them.
fn read_by(
    shared: &Shared,
    mut stream: &TcpStream,
    bytes: &mut [u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut filled = 0;
    while filled < bytes.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || shared.stopping.load(Ordering::Acquire) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Short, so that a stop is not kept waiting by a silent peer.
        stream.set_read_timeout(Some(left.min(Duration::from_millis(100))))?;
        match stream.read(&mut bytes[filled..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => filled += count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Do what the host says, until it closes the connection (`Ok`) or something is wrong with it. The
/// pacing thread lives as long as this call.
fn converse(shared: &Arc<Shared>, stream: TcpStream) -> io::Result<()> {
    let over = Arc::new(AtomicBool::new(false));
    let pacing = std::thread::Builder::new()
        .name("usbmic-iso".into())
        .spawn({
            let shared = Arc::clone(shared);
            let over = Arc::clone(&over);
            move || pace(&shared, &over)
        })?;
    let result = read_commands(shared, &mut BufReader::with_capacity(16 * 1024, stream));
    over.store(true, Ordering::Release);
    shared.alarm.ring();
    match pacing.join() {
        // It fails first when the host has gone and there was an answer to send.
        Ok(sent) => result.and(sent),
        Err(_) => Err(io::Error::other("the pacing thread panicked")),
    }
}

fn read_commands(shared: &Shared, stream: &mut impl Read) -> io::Result<()> {
    let mut payload = Vec::new();
    loop {
        let mut header = [0; HEADER];
        // An end between two commands is a host that is done; inside one it is not.
        if stream.read(&mut header[..1])? == 0 {
            return Ok(());
        }
        stream.read_exact(&mut header[1..])?;
        let submit = match Command::parse(&header).map_err(io::Error::other)? {
            Command::Unlink { seqnum, victim } => {
                let mut link = shared.lock();
                let Link { device, out, .. } = &mut *link;
                let waiting = device.unlink(seqnum, victim, out);
                link.send()?;
                shared.observer.event(Event::Unlinked {
                    at: shared.clock.now(),
                    victim,
                    waiting,
                });
                continue;
            }
            Command::Submit(submit) => submit,
        };
        // Both lengths are within the protocol module's bounds.
        payload.resize(submit.data_len() + submit.descriptors_len(), 0);
        stream.read_exact(&mut payload)?;
        let descriptors = &payload[submit.data_len()..];
        let mut link = shared.lock();
        let Link { device, out, .. } = &mut *link;
        if let Some(packets) = submit.packets {
            let mut list = device.spare_packets();
            proto::parse_iso(descriptors, submit.length, &mut list).map_err(io::Error::other)?;
            let outcome = device
                .isochronous(&submit, list, &*shared.clock, out)
                .map_err(io::Error::other)?;
            link.tell_source();
            if outcome == Queued::Stalled {
                link.send()?;
            }
            shared.observer.event(Event::Queued {
                at: shared.clock.now(),
                seqnum: submit.seqnum,
                packets,
                length: submit.length,
                requested: submit.start_frame,
                outcome,
            });
            // The pacing thread has slept without an end if nothing waited.
            if matches!(outcome, Queued::Waiting { depth: 1, .. }) {
                shared.alarm.ring();
            }
        } else {
            let outcome = device.control(&submit, out);
            let setting = device.setting();
            // Before the answer: a host that has it finds the source knowing.
            link.tell_source();
            link.send()?;
            shared.observer.event(Event::Control {
                at: shared.clock.now(),
                setup: submit.setup,
                outcome,
                setting,
            });
        }
    }
}

/// The pacing thread: answer each transfer when its time has come.
fn pace(shared: &Shared, over: &AtomicBool) -> io::Result<()> {
    let _class = ProAudio::join();
    while !over.load(Ordering::Acquire) && !shared.stopping.load(Ordering::Acquire) {
        let next = {
            let mut link = shared.lock();
            let link = &mut *link;
            while let Some(answered) =
                link.device
                    .answer_due(&*shared.clock, &mut *link.source, &mut link.out)
            {
                if let Err(error) = link.send() {
                    // The reading thread may be waiting for a host that no longer reads.
                    if let Some(stream) = &link.stream {
                        hang_up(stream);
                    }
                    return Err(error);
                }
                shared.observer.event(Event::Answered {
                    answered,
                    sent: shared.clock.now(),
                });
            }
            link.device.next_due()
        };
        let Some(due) = next else {
            shared.alarm.sleep(None);
            continue;
        };
        let left = due - shared.clock.now();
        if left > SPIN {
            // Then around again: a cancellation may have changed what is next.
            shared.alarm.sleep(Some(left - SPIN));
        } else {
            while shared.clock.now() < due {
                std::hint::spin_loop();
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
use crate::os::{Alarm, ProAudio, SYSTEM_PROCESS, hang_up, peer_process};
#[cfg(not(windows))]
use elsewhere::{Alarm, ProAudio, SYSTEM_PROCESS, hang_up, peer_process};

/// Stand-ins for what `crate::os` asks of Windows: enough for the tests.
#[cfg(not(windows))]
mod elsewhere {
    use super::{Duration, Hns, Mutex, PoisonError, io};
    use std::net::{Shutdown, SocketAddrV4, TcpStream};
    use std::sync::Condvar;

    pub(super) const SYSTEM_PROCESS: u32 = 4;

    pub(super) fn peer_process(_peer: SocketAddrV4, _local: SocketAddrV4) -> Option<u32> {
        None
    }

    pub(super) fn hang_up(stream: &TcpStream) {
        let _ = stream.shutdown(Shutdown::Both);
    }

    pub(super) struct ProAudio;

    impl ProAudio {
        pub(super) fn join() -> Option<Self> {
            None
        }
    }

    pub(super) struct Alarm {
        rung: Mutex<bool>,
        change: Condvar,
    }

    impl Alarm {
        #[allow(clippy::unnecessary_wraps)] // As on Windows.
        pub(super) fn new() -> io::Result<Self> {
            Ok(Self {
                rung: Mutex::new(false),
                change: Condvar::new(),
            })
        }

        pub(super) fn ring(&self) {
            *self.rung.lock().unwrap_or_else(PoisonError::into_inner) = true;
            self.change.notify_one();
        }

        pub(super) fn sleep(&self, duration: Option<Hns>) {
            let rung = self.rung.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = |rung: &mut bool| !*rung;
            let mut rung = match duration {
                Some(duration) => {
                    let duration = Duration::from_nanos(duration.max(0).unsigned_abs() * 100);
                    self.change
                        .wait_timeout_while(rung, duration, waiting)
                        .map_or_else(|error| error.into_inner().0, |(rung, _)| rung)
                }
                None => self
                    .change
                    .wait_while(rung, waiting)
                    .unwrap_or_else(PoisonError::into_inner),
            };
            *rung = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_127_0_0_1_is_heard_and_by_the_kernel_policy_only_the_kernel() {
        let at = |text: &str| text.parse::<SocketAddr>().expect("an address");
        let local = at("127.0.0.1:9");
        for policy in [PeerPolicy::Kernel, PeerPolicy::Loopback] {
            assert!(identify(at("127.0.0.2:1"), local, policy).is_err());
            assert!(identify(at("192.0.2.1:1"), local, policy).is_err());
            assert!(identify(at("[::1]:1"), local, policy).is_err());
        }
        assert!(identify(at("127.0.0.1:1"), local, PeerPolicy::Loopback).is_ok());
        assert!(identify(at("127.0.0.1:1"), local, PeerPolicy::Kernel).is_err());
        assert_eq!(PeerPolicy::default(), PeerPolicy::Kernel);
    }
}
