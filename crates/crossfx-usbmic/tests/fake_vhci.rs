//! The server against a stand-in for usbip-win2's host controller: a TCP client that attaches,
//! enumerates the device as Windows does, keeps isochronous transfers waiting, and checks every
//! answer as strictly as the driver does (`drivers/ude/wsk_receive.cpp`), where a wrong one costs
//! the device its connection.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossfx_usbmic::server::{Config, Event, Observer, PeerPolicy, Server, Unobserved};
use crossfx_usbmic::source::{Tone, ring};
use crossfx_usbmic::{FrameSource, Identity, StartFrame, SystemClock};

const PACKET: u32 = 196;

fn config(peer: PeerPolicy) -> Config {
    Config {
        identity: Identity {
            vendor: 0xF055,
            product: 0x0002,
            release: 0x0130,
            manufacturer: "CrossFX".into(),
            name: "Test Microphone".into(),
            serial: "0123456789AB".into(),
        },
        start_frame: StartFrame::Stream,
        peer,
    }
}

#[derive(Default)]
struct Journal(Mutex<Vec<String>>);

impl Observer for Journal {
    fn event(&self, event: Event) {
        let line = match event {
            Event::Refused { reason, .. } => format!("refused: {reason}"),
            Event::Imported { .. } => "imported".into(),
            Event::Closed { reason } => format!("closed: {reason}"),
            _ => return,
        };
        self.0.lock().expect("the journal").push(line);
    }
}

impl Journal {
    fn lines(&self) -> Vec<String> {
        self.0.lock().expect("the journal").clone()
    }
}

fn start(source: impl FrameSource + 'static) -> Server {
    start_with(source, PeerPolicy::Loopback, Arc::new(Unobserved))
}

fn start_with(
    source: impl FrameSource + 'static,
    peer: PeerPolicy,
    observer: Arc<dyn Observer>,
) -> Server {
    Server::start(
        &config(peer),
        Box::new(source),
        Arc::new(SystemClock),
        observer,
    )
    .expect("a server")
}

fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "not in ten seconds: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// An answer, as far as it goes for all kinds.
#[derive(Debug)]
struct Answer {
    command: u32,
    seqnum: u32,
    status: i32,
    start_frame: i32,
    data: Vec<u8>,
}

/// What the driver remembers of a transfer it has sent.
#[derive(Clone, Copy)]
enum Sent {
    In,
    Out,
    Iso(u32),
}

/// The driver's side of the connection.
struct Host {
    stream: TcpStream,
    seqnum: u32,
    sent: HashMap<u32, Sent>,
}

impl Host {
    fn connect(port: u16) -> Self {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect");
        stream.set_nodelay(true).expect("nodelay");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        Self {
            stream,
            seqnum: 1,
            sent: HashMap::new(),
        }
    }

    fn request_import(&mut self, bus_id: &str) -> u32 {
        let mut request = vec![1, 0x11, 0x80, 3, 0, 0, 0, 0];
        request.extend_from_slice(bus_id.as_bytes());
        request.resize(40, 0);
        self.stream.write_all(&request).expect("send");
        let header = self.read(8);
        assert_eq!(&header[..4], &[1, 0x11, 0, 3]);
        word(&header, 4)
    }

    /// Connect and import, as `import_remote_device` does.
    fn import(port: u16) -> Self {
        let mut host = Self::connect(port);
        assert_eq!(host.request_import("1-1"), 0);
        let device = host.read(312);
        assert_eq!(&device[256..260], b"1-1\0");
        assert_eq!(word(&device, 296), 3, "high speed");
        assert_eq!(&device[300..304], &[0xF0, 0x55, 0, 2]);
        host
    }

    fn read(&mut self, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        self.stream.read_exact(&mut bytes).expect("read");
        bytes
    }

    fn header(&mut self, command: u32, inbound: bool, endpoint: u32, body: [i32; 5]) -> Vec<u8> {
        // The driver keeps the direction in the lowest bit.
        self.seqnum += 2;
        let seqnum = self.seqnum & !1 | u32::from(inbound);
        let mut bytes = Vec::new();
        for field in [command, seqnum, 0x0001_0001, u32::from(inbound), endpoint] {
            bytes.extend_from_slice(&field.to_be_bytes());
        }
        for field in body {
            bytes.extend_from_slice(&field.to_be_bytes());
        }
        bytes.resize(48, 0);
        bytes
    }

    fn control(&mut self, setup: [u8; 8]) -> Answer {
        let inbound = setup[0] & 0x80 != 0;
        let length = i32::from(u16::from_le_bytes([setup[6], setup[7]]));
        let mut bytes = self.header(1, inbound, 0, [0x200, length, 0, -1, 0]);
        bytes[40..].copy_from_slice(&setup);
        if !inbound {
            bytes.resize(48 + usize::try_from(length).expect("small"), 0xEE);
        }
        let seqnum = word(&bytes, 4);
        let kind = if inbound { Sent::In } else { Sent::Out };
        self.sent.insert(seqnum, kind);
        self.stream.write_all(&bytes).expect("send");
        let answer = self.answer();
        assert_eq!((answer.command, answer.seqnum), (3, seqnum));
        answer
    }

    fn submit_iso(&mut self, packets: u32) -> u32 {
        let count = i32::try_from(packets).expect("small");
        let length = count * i32::try_from(PACKET).expect("small");
        let mut bytes = self.header(1, true, 1, [2, length, 0, count, 4]);
        for index in 0..packets {
            for field in [index * PACKET, PACKET, 0, 0] {
                bytes.extend_from_slice(&field.to_be_bytes());
            }
        }
        let seqnum = word(&bytes, 4);
        self.sent.insert(seqnum, Sent::Iso(packets));
        self.stream.write_all(&bytes).expect("send");
        seqnum
    }

    /// Cancel a transfer. The driver forgets it at once, whatever still comes.
    fn unlink(&mut self, victim: u32) -> u32 {
        let mut bytes = self.header(2, false, 0, [0; 5]);
        bytes[20..24].copy_from_slice(&victim.to_be_bytes());
        self.stream.write_all(&bytes).expect("send");
        word(&bytes, 4)
    }

    /// Read one answer and hold it to the driver's rules.
    fn answer(&mut self) -> Answer {
        let header = self.read(48);
        let command = word(&header, 0);
        let seqnum = word(&header, 4);
        assert!(header[8..20].iter().all(|byte| *byte == 0));
        let status = word(&header, 20).cast_signed();
        let actual = word(&header, 24) as usize;
        let mut answer = Answer {
            command,
            seqnum,
            status,
            start_frame: word(&header, 28).cast_signed(),
            data: Vec::new(),
        };
        if command == 4 {
            return answer;
        }
        assert_eq!(command, 3, "an answer to a transfer or to a cancellation");
        let packets = word(&header, 32);
        match self.sent.remove(&seqnum).expect("a transfer that was sent") {
            Sent::Out => assert_eq!(packets, 0),
            Sent::In => {
                assert_eq!(packets, 0);
                answer.data = self.read(actual);
            }
            Sent::Iso(sent) => {
                assert_eq!(packets, sent, "as many packets as were asked for");
                answer.data = self.read(actual);
                let descriptors = self.read(packets as usize * 16);
                let mut total = 0;
                for (index, descriptor) in (0..).zip(descriptors.as_chunks::<16>().0) {
                    assert_eq!(word(descriptor, 0), index * PACKET, "the offset is kept");
                    assert_eq!(word(descriptor, 4), PACKET);
                    assert!(word(descriptor, 8) <= PACKET);
                    total += word(descriptor, 8) as usize;
                }
                assert_eq!(total, actual, "the packets add up");
            }
        }
        answer
    }

    fn open_microphone(&mut self, open: bool) {
        let answer = self.control([1, 11, u8::from(open), 0, 1, 0, 0, 0]);
        assert_eq!(answer.status, 0);
    }

    /// Whether the server has closed the connection.
    fn closed(&mut self) -> bool {
        matches!(self.stream.read(&mut [0]), Ok(0) | Err(_))
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// What `usbccgp` and `usbaudio` ask of a device before anyone records.
#[test]
fn windows_enumeration_finds_a_microphone() {
    let mut server = start(Tone::default());
    let mut host = Host::import(server.port());
    let device = host.control([0x80, 6, 0, 1, 0, 0, 18, 0]);
    assert_eq!((device.status, device.data.len()), (0, 18));
    assert_eq!(&device.data[8..12], &[0x55, 0xF0, 2, 0]);
    // The qualifier: none, and that is no fault.
    assert_eq!(host.control([0x80, 6, 0, 6, 0, 0, 10, 0]).status, -32);
    let short = host.control([0x80, 6, 0, 2, 0, 0, 9, 0]);
    let total = u16::from_le_bytes([short.data[2], short.data[3]]);
    let [low, high] = total.to_le_bytes();
    let whole = host.control([0x80, 6, 0, 2, 0, 0, low, high]);
    assert_eq!(whole.data.len(), usize::from(total));
    let name = host.control([0x80, 6, 2, 3, 9, 4, 255, 0]);
    let units: Vec<u16> = name.data[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    assert_eq!(
        String::from_utf16(&units).expect("UTF-16"),
        "Test Microphone"
    );
    assert_eq!(host.control([0, 9, 1, 0, 0, 0, 0, 0]).status, 0);
    // A class request with data: the data is read, or the next answer would be garbage.
    assert_eq!(host.control([0x21, 1, 0, 2, 0, 2, 2, 0]).status, -32);
    assert_eq!(host.control([0x80, 8, 0, 0, 0, 0, 1, 0]).data, [1]);
    // Though the host keeps its side open.
    let began = Instant::now();
    server.stop();
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(host.closed());
}

/// A second of recording: the tone whole and in order, at the pace of the clock.
#[test]
fn a_recording_is_whole_and_takes_its_time() {
    let server = start(Tone::default());
    let mut host = Host::import(server.port());
    host.open_microphone(true);
    let began = Instant::now();
    for _ in 0..2 {
        host.submit_iso(10);
    }
    let mut frames = Vec::new();
    for round in 0..100 {
        let answer = host.answer();
        assert_eq!((answer.command, answer.status), (3, 0));
        assert_eq!(answer.data.len(), 1920);
        assert_eq!(answer.start_frame, round * 10);
        frames.extend(answer.data.as_chunks::<4>().0.iter().map(|frame| {
            [
                i16::from_le_bytes([frame[0], frame[1]]),
                i16::from_le_bytes([frame[2], frame[3]]),
            ]
        }));
        host.submit_iso(10);
    }
    let took = began.elapsed();
    let mut expected = vec![[0; 2]; frames.len()];
    Tone::default().pull(&mut expected);
    assert!(frames == expected, "the tone came through changed");
    // Never early; late by what a busy build machine makes of it.
    assert!(took >= Duration::from_millis(995), "{took:?}");
    assert!(took < Duration::from_millis(1_500), "{took:?}");
}

/// Cancellations sent while the answers are on their way: every transfer ends exactly once.
#[test]
fn cancellations_race_with_answers() {
    let server = start(Tone::default());
    let mut host = Host::import(server.port());
    host.open_microphone(true);
    let (mut late, mut in_time) = (0, 0);
    for round in 0..150_u64 {
        let victim = host.submit_iso(1);
        // Around the millisecond at which it is due.
        std::thread::sleep(Duration::from_micros(round * 37 % 2_000));
        let cancelling = host.unlink(victim);
        let first = host.answer();
        if first.command == 3 {
            // Answered first: the cancellation came too late, and says so.
            assert_eq!(first.seqnum, victim);
            let second = host.answer();
            assert_eq!(
                (second.command, second.seqnum, second.status),
                (4, cancelling, 0)
            );
            late += 1;
        } else {
            assert_eq!((first.seqnum, first.status), (cancelling, -104));
            // An answer after this one would fail as unknown.
            host.sent.remove(&victim);
            in_time += 1;
        }
    }
    assert!(late > 0 && in_time > 0, "{late} late, {in_time} in time");
}

/// The microphone closed with transfers waiting, and opened again: nothing of the old stream is
/// answered, and the source hears of both.
#[test]
fn closing_in_the_middle_of_a_queue_leaves_nothing_behind() {
    let (mut writer, reader) = ring(4_800);
    let server = start(reader);
    let mut host = Host::import(server.port());
    assert!(!writer.streaming());
    for _ in 0..5 {
        writer.push(&[[7, -7]; 480]);
        host.open_microphone(true);
        assert!(writer.streaming());
        let old: Vec<u32> = (0..4).map(|_| host.submit_iso(200)).collect();
        host.open_microphone(false);
        eventually("the source hears of it", || !writer.streaming());
        for seqnum in old {
            host.sent.remove(&seqnum);
            host.unlink(seqnum);
            let answer = host.answer();
            assert_eq!((answer.command, answer.status), (4, -104));
        }
        host.open_microphone(true);
        host.submit_iso(10);
        let answer = host.answer();
        assert_eq!(&answer.data[..4], &[7, 0, 249, 255]);
        host.open_microphone(false);
    }
}

/// What the source does not have is silence, and the transfer is on time all the same.
#[test]
fn an_empty_ring_is_silence() {
    let (mut writer, reader) = ring(480);
    let server = start(reader);
    let mut host = Host::import(server.port());
    host.open_microphone(true);
    assert_eq!(writer.push(&[[1, 1]; 100]), 100);
    host.submit_iso(10);
    let answer = host.answer();
    assert_eq!(answer.data.len(), 1920);
    assert_eq!(&answer.data[396..404], &[1, 0, 1, 0, 0, 0, 0, 0]);
    assert!(answer.data[400..].iter().all(|byte| *byte == 0));
}

#[test]
fn a_second_client_finds_no_one() {
    let server = start(Tone::default());
    let host = Host::import(server.port());
    // The listening socket is closed right after the import is granted.
    eventually("the port is closed", || {
        TcpStream::connect((Ipv4Addr::LOCALHOST, server.port())).is_err()
    });
    assert!(server.imported() && !server.ended());
    drop(host);
    eventually("the server notices the host is gone", || server.ended());
}

/// Whoever is not the host, or does not speak the protocol, does not use up the one chance.
#[test]
fn strangers_are_let_go_and_the_host_still_gets_in() {
    let journal = Arc::new(Journal::default());
    let server = start_with(
        Tone::default(),
        PeerPolicy::Loopback,
        Arc::clone(&journal) as Arc<dyn Observer>,
    );
    let mut stranger = Host::connect(server.port());
    stranger
        .stream
        .write_all(b"GET / HTTP/1.1\r\n\r\n")
        .expect("send");
    assert!(stranger.closed());

    let mut curious = Host::connect(server.port());
    curious
        .stream
        .write_all(&[1, 0x11, 0x80, 5, 0, 0, 0, 0])
        .expect("send");
    assert_eq!(curious.read(12), [1, 0x11, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(curious.closed());

    let mut mistaken = Host::connect(server.port());
    assert_eq!(mistaken.request_import("1-2"), 4);
    assert!(mistaken.closed());

    // Half a request, and gone.
    let mut hasty = Host::connect(server.port());
    hasty.stream.write_all(&[1, 0x11, 0x80]).expect("send");
    drop(hasty);

    let _host = Host::import(server.port());
    // It is written down once the answer is out.
    eventually("the import", || journal.lines().len() == 5);
    let lines = journal.lines();
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert!(lines[..4].iter().all(|line| line.starts_with("refused")));
    assert_eq!(lines[4], "imported");
}

/// This test is a program, not the kernel.
#[test]
fn the_kernel_policy_lets_no_program_in() {
    let journal = Arc::new(Journal::default());
    let server = start_with(
        Tone::default(),
        PeerPolicy::Kernel,
        Arc::clone(&journal) as Arc<dyn Observer>,
    );
    let mut host = Host::connect(server.port());
    let _ = host.stream.write_all(&[1, 0x11, 0x80, 3, 0, 0, 0, 0]);
    assert!(host.closed());
    eventually("the refusal", || !journal.lines().is_empty());
    assert!(journal.lines()[0].contains("not the kernel"));
    assert!(!server.imported() && !server.ended());
}

/// After the import nothing hostile is answered: the connection ends, and the server with it.
#[test]
fn garbage_ends_the_connection() {
    type Garbage<'a> = &'a dyn Fn(&mut Host) -> Vec<u8>;
    let commands: [Garbage; 6] = [
        &|_| vec![0xFF; 48],
        // A length past the bound, negative, and too many packets.
        &|host| host.header(1, false, 0, [0, i32::MAX, 0, -1, 0]),
        &|host| host.header(1, false, 0, [0, -1, 0, -1, 0]),
        &|host| host.header(1, true, 1, [0, 1960, 0, 100_000, 4]),
        // A packet outside the buffer.
        &|host| {
            let mut bytes = host.header(1, true, 1, [0, 196, 0, 1, 4]);
            bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 196, 0, 0, 0, 0, 0, 0, 0, 0]);
            bytes
        },
        // An answer, from the side that asks.
        &|host| host.header(3, true, 0, [0; 5]),
    ];
    for command in commands {
        let server = start(Tone::default());
        let mut host = Host::import(server.port());
        let bytes = command(&mut host);
        host.stream.write_all(&bytes).expect("send");
        assert!(host.closed());
        eventually("the server ends", || server.ended());
    }
}

/// Too many transfers waiting is the same.
#[test]
fn a_flood_ends_the_connection() {
    let server = start(Tone::default());
    let mut host = Host::import(server.port());
    host.open_microphone(true);
    let mut bytes = host.header(1, true, 1, [0, 1024 * 196, 0, 1024, 4]);
    for index in 0..1024_u32 {
        for field in [index * PACKET, PACKET, 0, 0] {
            bytes.extend_from_slice(&field.to_be_bytes());
        }
    }
    for _ in 0..400 {
        if host.stream.write_all(&bytes).is_err() {
            break;
        }
    }
    eventually("the server ends", || server.ended());
}

/// A packet cut off by the end of the connection, and a server stopped at every stage.
#[test]
fn every_end_is_an_end() {
    let server = start(Tone::default());
    let mut host = Host::import(server.port());
    host.stream.write_all(&[0, 0, 0, 1, 0]).expect("send");
    host.stream.shutdown(Shutdown::Write).expect("shutdown");
    eventually("the server ends", || server.ended());

    // Before anyone came, in the middle of a handshake, and with transfers waiting.
    start(Tone::default()).stop();
    let mut server = start(Tone::default());
    let mut host = Host::connect(server.port());
    host.stream.write_all(&[1, 0x11]).expect("send");
    std::thread::sleep(Duration::from_millis(50));
    let began = Instant::now();
    server.stop();
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(server.ended() && !server.imported());

    let journal = Arc::new(Journal::default());
    let mut server = start_with(
        Tone::default(),
        PeerPolicy::Loopback,
        Arc::clone(&journal) as Arc<dyn Observer>,
    );
    let mut host = Host::import(server.port());
    host.open_microphone(true);
    host.submit_iso(1000);
    let began = Instant::now();
    server.stop();
    server.stop();
    assert!(began.elapsed() < Duration::from_millis(900));
    assert!(host.closed());
    assert_eq!(journal.lines(), ["imported", "closed: stopped"]);
}
