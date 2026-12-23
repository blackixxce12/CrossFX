use super::*;
use crate::proto::HEADER;
use crate::source::Frame;
use std::sync::atomic::{AtomicI64, Ordering};

/// A clock the test moves. The interrupt time is a minute ahead of the counter.
struct Hand(AtomicI64);

const AHEAD: Hns = 60_000 * MILLISECOND;

impl Hand {
    fn new() -> Self {
        Self(AtomicI64::new(1_000 * MILLISECOND))
    }
    fn wind(&self, by: Hns) {
        self.0.fetch_add(by, Ordering::Relaxed);
    }
}

impl Clock for Hand {
    fn now(&self) -> Hns {
        self.0.load(Ordering::Relaxed)
    }
    fn interrupt_time(&self) -> Hns {
        self.now() + AHEAD
    }
    fn coarse_interrupt_time(&self) -> Hns {
        self.now() + AHEAD
    }
}

/// Counts up, a frame at a time.
struct Counter(i16);

impl FrameSource for Counter {
    fn pull(&mut self, frames: &mut [Frame]) -> usize {
        for frame in frames.iter_mut() {
            *frame = [self.0, -self.0];
            self.0 += 1;
        }
        frames.len()
    }
}

fn device() -> Device {
    Device::new(
        &Identity {
            vendor: 1,
            product: 2,
            release: 0x0130,
            manufacturer: "Maker".into(),
            name: "Name".into(),
            serial: "1".into(),
        },
        StartFrame::Bus,
    )
}

fn request(inbound: bool, bytes: [u8; 8]) -> Submit {
    let setup = Setup::parse(bytes);
    Submit {
        seqnum: 3,
        inbound,
        endpoint: 0,
        length: usize::from(setup.length),
        start_frame: 0,
        packets: None,
        setup,
    }
}

/// The status and the data of the one answer in `out`.
fn answer(out: &[u8]) -> (i32, Vec<u8>) {
    assert_eq!(&out[..4], &[0, 0, 0, 3]);
    let word = |at: usize| i32::from_be_bytes(out[at..at + 4].try_into().expect("four"));
    (word(20), out[HEADER..].to_vec())
}

fn ask(device: &mut Device, inbound: bool, bytes: [u8; 8]) -> (i32, Vec<u8>) {
    let mut out = Vec::new();
    device.control(&request(inbound, bytes), &mut out);
    answer(&out)
}

fn choose(device: &mut Device, setting: u8) {
    assert_eq!(
        ask(device, false, [1, 11, setting, 0, 1, 0, 0, 0]),
        (0, vec![])
    );
}

/// `count` packets of 196 bytes, one after another.
fn packets(count: u32) -> Vec<IsoPacket> {
    (0..count)
        .map(|index| IsoPacket {
            offset: index * 196,
            length: 196,
        })
        .collect()
}

fn transfer(seqnum: u32, count: u32) -> Submit {
    Submit {
        seqnum,
        inbound: true,
        endpoint: 1,
        length: count as usize * 196,
        start_frame: 0,
        packets: Some(count as usize),
        setup: Setup::parse([0; 8]),
    }
}

fn queue(device: &mut Device, clock: &Hand, seqnum: u32, count: u32) -> Queued {
    let mut out = Vec::new();
    let queued = device
        .isochronous(&transfer(seqnum, count), packets(count), clock, &mut out)
        .expect("room");
    assert_eq!(out.is_empty(), queued != Queued::Stalled);
    queued
}

fn unlink(device: &mut Device, victim: u32) -> i32 {
    let mut out = Vec::new();
    device.unlink(99, victim, &mut out);
    assert_eq!(out.len(), HEADER);
    assert_eq!(&out[..8], &[0, 0, 0, 4, 0, 0, 0, 99]);
    i32::from_be_bytes(out[20..24].try_into().expect("four"))
}

#[test]
fn descriptors_are_cut_to_what_is_asked_for() {
    let mut device = device();
    let (status, bytes) = ask(&mut device, true, [0x80, 6, 0, 1, 0, 0, 18, 0]);
    assert_eq!((status, bytes.len()), (0, 18));
    let (status, bytes) = ask(&mut device, true, [0x80, 6, 0, 2, 0, 0, 9, 0]);
    assert_eq!((status, bytes.len()), (0, 9));
    assert_eq!(bytes[2], 100);
    let (status, bytes) = ask(&mut device, true, [0x80, 6, 0, 2, 0, 0, 255, 0]);
    assert_eq!((status, bytes.len()), (0, 100));
    // The SETUP packet asks for more than the buffer takes.
    let mut short = request(true, [0x80, 6, 0, 2, 0, 0, 255, 0]);
    short.length = 4;
    let mut out = Vec::new();
    assert_eq!(device.control(&short, &mut out), Control::Done(4));
    assert_eq!(out.len(), HEADER + 4);
}

#[test]
fn what_the_device_does_not_know_stalls() {
    let mut device = device();
    for (inbound, setup) in [
        (true, [0x80, 6, 0, 6, 0, 0, 10, 0]),    // the qualifier
        (true, [0x80, 6, 0xEE, 3, 0, 0, 18, 0]), // Microsoft's string
        (true, [0x80, 6, 0, 0x0F, 0, 0, 5, 0]),  // the BOS
        (true, [0xA1, 0x81, 0, 2, 0, 2, 2, 0]),  // an audio control's value
        (true, [0xA2, 0x81, 0, 1, 0x81, 0, 3, 0]),
        (false, [0x21, 1, 0, 2, 0, 2, 2, 0]),
        (false, [0, 9, 2, 0, 0, 0, 0, 0]), // a second configuration
        (false, [1, 11, 2, 0, 1, 0, 0, 0]), // a third setting
        (false, [1, 11, 1, 0, 0, 0, 0, 0]), // the control interface's second
        (false, [1, 11, 0, 0, 2, 0, 0, 0]), // a third interface
        (true, [0, 9, 1, 0, 0, 0, 0, 0]),  // the wrong way round
        (false, [0x80, 6, 0, 1, 0, 0, 18, 0]),
    ] {
        assert_eq!(
            ask(&mut device, inbound, setup),
            (STATUS_STALL, vec![]),
            "{setup:02x?}"
        );
    }
    let mut elsewhere = request(true, [0x80, 6, 0, 1, 0, 0, 18, 0]);
    elsewhere.endpoint = 1;
    assert_eq!(
        device.control(&elsewhere, &mut Vec::new()),
        Control::Stalled
    );
}

#[test]
fn the_configuration_and_the_settings_are_kept() {
    let mut device = device();
    let configuration = [0x80, 8, 0, 0, 0, 0, 1, 0];
    let setting = [0x81, 10, 0, 0, 1, 0, 1, 0];
    assert_eq!(ask(&mut device, true, configuration), (0, vec![0]));
    assert_eq!(
        ask(&mut device, false, [0, 9, 1, 0, 0, 0, 0, 0]),
        (0, vec![])
    );
    assert_eq!(ask(&mut device, true, configuration), (0, vec![1]));
    assert_eq!(ask(&mut device, true, setting), (0, vec![0]));
    choose(&mut device, 1);
    assert!(device.streaming());
    assert_eq!(ask(&mut device, true, setting), (0, vec![1]));
    assert_eq!(
        ask(&mut device, true, [0x82, 0, 0, 0, 0x81, 0, 2, 0]),
        (0, vec![0, 0])
    );
    assert_eq!(
        ask(&mut device, false, [2, 1, 0, 0, 0x81, 0, 0, 0]),
        (0, vec![])
    );
    assert_eq!(device.setting(), 1);
    // The port's reset closes the microphone.
    assert_eq!(
        ask(&mut device, false, [0x23, 3, 4, 0, 1, 0, 0, 0]),
        (0, vec![])
    );
    assert_eq!(device.setting(), 0);
    assert!(!device.streaming());
}

#[test]
fn transfers_are_answered_at_their_time_with_the_data_closed_up() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), Counter(0), Vec::new());
    choose(&mut device, 1);
    let Queued::Waiting {
        depth: 1,
        anchored: true,
        ..
    } = queue(&mut device, &clock, 1, 10)
    else {
        panic!("the first transfer begins the stream");
    };
    clock.wind(MILLISECOND);
    let Queued::Waiting {
        depth: 2,
        anchored: false,
        ..
    } = queue(&mut device, &clock, 2, 10)
    else {
        panic!("the second follows it");
    };
    assert_eq!(device.next_due(), Some(1_010 * MILLISECOND));
    assert_eq!(device.answer_due(&clock, &mut source, &mut out), None);
    assert!(out.is_empty());
    clock.wind(9 * MILLISECOND);
    let answered = device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    assert_eq!((answered.seqnum, answered.packets), (1, 10));
    assert_eq!((answered.frames, answered.frames_there), (480, 480));
    // The bus's time when the transfer began, not when it ended.
    assert_eq!(answered.start_frame, 61_000);
    assert_eq!(out.len(), HEADER + 1920 + 160);
    // The data has no gaps, though the packets' places have.
    for (index, frame) in out[HEADER..HEADER + 1920]
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
    {
        let value = i16::try_from(index).expect("small");
        assert_eq!(&frame[..2], &value.to_le_bytes());
        assert_eq!(&frame[2..], &(-value).to_le_bytes());
    }
    for (index, descriptor) in out[HEADER + 1920..].as_chunks::<16>().0.iter().enumerate() {
        let word = |at: usize| u32::from_be_bytes(descriptor[at..at + 4].try_into().expect("four"));
        assert_eq!(word(0) as usize, index * 196);
        assert_eq!((word(4), word(8), word(12)), (196, 192, 0));
    }
    assert_eq!(device.answer_due(&clock, &mut source, &mut out), None);
    clock.wind(10 * MILLISECOND);
    let answered = device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    assert_eq!((answered.seqnum, answered.start_frame), (2, 61_010));
    assert_eq!(device.next_due(), None);
}

/// The host's thread is late by fits and starts; the pace does not drift by a sample.
#[test]
fn the_pace_is_the_clocks_and_not_the_hosts() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), crate::source::Tone::default(), Vec::new());
    choose(&mut device, 1);
    let began = clock.now();
    let mut frames = 0;
    for seqnum in 0..2 {
        queue(&mut device, &clock, seqnum, 10);
    }
    for round in 0..6_000_u32 {
        let due = device.next_due().expect("waiting");
        // Up to 30 ms late, which leaves nothing waiting.
        let late = Hns::from(round * 7 % 31) * MILLISECOND;
        clock.wind((due - clock.now()).max(0) + if round % 10 == 0 { late } else { 0 });
        out.clear();
        while let Some(answered) = device.answer_due(&clock, &mut source, &mut out) {
            frames += answered.frames;
            assert_eq!(answered.timing.stream_start, began);
            let queued = queue(&mut device, &clock, round, 10);
            assert!(matches!(
                queued,
                Queued::Waiting {
                    anchored: false,
                    ..
                }
            ));
        }
    }
    let passed = clock.now() - began;
    let expected = passed * 48 / MILLISECOND;
    let off = expected - Hns::try_from(frames).expect("small");
    assert!((0..=480).contains(&off), "{off} frames behind");
}

#[test]
fn a_host_that_stayed_away_begins_at_the_present() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), Counter(0), Vec::new());
    choose(&mut device, 1);
    queue(&mut device, &clock, 1, 10);
    clock.wind(10 * MILLISECOND);
    device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    // Within the limit the stream goes on where it was, past it at the present.
    clock.wind(GIVE_UP);
    let Queued::Waiting {
        timing,
        anchored: false,
        ..
    } = queue(&mut device, &clock, 2, 10)
    else {
        panic!("still the same stream");
    };
    assert_eq!(timing.start, clock.now() - GIVE_UP);
    clock.wind(GIVE_UP + 11 * MILLISECOND);
    let Queued::Waiting {
        timing,
        anchored: true,
        ..
    } = queue(&mut device, &clock, 3, 10)
    else {
        panic!("anew");
    };
    assert_eq!(timing.start, clock.now());
}

#[test]
fn a_transfer_ends_once_answered_or_cancelled() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), Counter(0), Vec::new());
    choose(&mut device, 1);
    for seqnum in 1..=3 {
        queue(&mut device, &clock, seqnum, 10);
    }
    clock.wind(10 * MILLISECOND);
    device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    assert_eq!(unlink(&mut device, 1), 0);
    assert_eq!(unlink(&mut device, 3), STATUS_UNLINKED);
    assert_eq!(unlink(&mut device, 3), 0);
    assert_eq!(unlink(&mut device, 77), 0);
    clock.wind(100 * MILLISECOND);
    let answered = device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    assert_eq!((answered.seqnum, answered.depth), (2, 0));
    assert_eq!(device.answer_due(&clock, &mut source, &mut out), None);
}

/// A stream cancelled whole and begun again at once does not wait for the time the cancelled
/// transfers had been given.
#[test]
fn cancelled_time_is_free_again() {
    let clock = Hand::new();
    let mut device = device();
    choose(&mut device, 1);
    for seqnum in 1..=8 {
        queue(&mut device, &clock, seqnum, 10);
    }
    clock.wind(MILLISECOND);
    for seqnum in 1..=8 {
        assert_eq!(unlink(&mut device, seqnum), STATUS_UNLINKED);
    }
    queue(&mut device, &clock, 9, 10);
    assert_eq!(device.next_due(), Some(clock.now() + 10 * MILLISECOND));
}

#[test]
fn closing_the_microphone_drops_what_waits() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), Counter(0), Vec::new());
    choose(&mut device, 1);
    for seqnum in 1..=3 {
        queue(&mut device, &clock, seqnum, 10);
    }
    choose(&mut device, 0);
    clock.wind(1_000 * MILLISECOND);
    assert_eq!(device.next_due(), None);
    assert_eq!(device.answer_due(&clock, &mut source, &mut out), None);
    // None of them was answered, and that is what a cancellation is told.
    assert_eq!(unlink(&mut device, 2), STATUS_UNLINKED);
    assert_eq!(unlink(&mut device, 2), 0);
    // What comes while the microphone is closed is refused, packet for packet.
    let mut refused = Vec::new();
    assert_eq!(
        device.isochronous(&transfer(4, 2), packets(2), &clock, &mut refused),
        Ok(Queued::Stalled)
    );
    assert_eq!(refused.len(), HEADER + 32);
    assert_eq!(answer(&refused).0, STATUS_STALL);
    assert_eq!(&refused[32..40], &[0, 0, 0, 2, 0, 0, 0, 2]);
    assert_eq!(
        &refused[HEADER + 16..HEADER + 24],
        &[0, 0, 0, 196, 0, 0, 0, 196]
    );
    assert_eq!(&refused[HEADER + 24..HEADER + 28], &[0; 4]);
    choose(&mut device, 1);
    queue(&mut device, &clock, 5, 10);
    assert_eq!(device.next_due(), Some(clock.now() + 10 * MILLISECOND));
}

/// A driver whose filter keeps the choice of the setting to itself still gets its sound.
#[test]
fn transfers_open_the_microphone_when_nothing_else_does() {
    let clock = Hand::new();
    let mut device = device();
    assert!(!device.streaming());
    assert!(matches!(
        queue(&mut device, &clock, 1, 10),
        Queued::Waiting { .. }
    ));
    assert!(device.streaming());
}

#[test]
fn the_queue_is_bounded_and_so_are_the_packets() {
    let clock = Hand::new();
    let (mut device, mut source, mut out) = (device(), Counter(0), Vec::new());
    choose(&mut device, 1);
    for seqnum in 0..u32::try_from(MAX_PENDING).expect("small") {
        queue(&mut device, &clock, seqnum, 1);
    }
    let one_more = device.isochronous(&transfer(999, 1), packets(1), &clock, &mut out);
    assert_eq!(one_more, Err(TooMany));
    choose(&mut device, 1);
    // Packets of any size: whole frames, and never more than a millisecond's.
    let sizes = [0, 3, 7, 192, 5_000];
    let odd: Vec<IsoPacket> = sizes
        .iter()
        .map(|length| IsoPacket {
            offset: 0,
            length: *length,
        })
        .collect();
    let submit = Submit {
        length: 5_000,
        ..transfer(1, 5)
    };
    device
        .isochronous(&submit, odd, &clock, &mut out)
        .expect("room");
    clock.wind(5 * MILLISECOND);
    let answered = device
        .answer_due(&clock, &mut source, &mut out)
        .expect("due");
    assert_eq!(answered.frames, 1 + 48 + 48);
    assert_eq!(out.len(), HEADER + 97 * 4 + 5 * 16);
}
