//! The device: a state machine that is told what the host sends and what time it is, and writes its
//! answers into a buffer. It has no socket, no thread and no clock of its own, so the tests walk it
//! through any order of events.
//!
//! # When an isochronous transfer is answered
//!
//! `usbaudio.sys` keeps a few transfers waiting at the device, and each answer hands it a stretch
//! of sound. With no bus to set the pace, the answers do: a cursor runs through the stream, each
//! transfer takes its packets' milliseconds from it, and is answered when they have passed. The
//! cursor follows the performance counter and not the moment a transfer came in, so a transfer that
//! comes late is made up for at once and the pace stays exact; only a host that stayed away for
//! longer than [`GIVE_UP`] begins anew at the present.
//!
//! # Cancellation
//!
//! The host answers its own caller as soon as it has sent the cancellation, but the protocol wants
//! one definite end for a transfer: either its answer, or the cancellation's `-ECONNRESET`, never
//! both. The caller holds one lock over a call here and over sending what it wrote, which makes
//! the order on the wire the order here.

use std::collections::VecDeque;

use crate::clock::{Clock, Hns, MILLISECOND, StartFrame, Timing, bus_offset};
use crate::descriptors::{Descriptors, ENDPOINT, INTERFACES, Identity, STREAMING_INTERFACE};
use crate::proto::{self, DeviceRecord, IsoPacket, STATUS_STALL, STATUS_UNLINKED, Setup, Submit};
use crate::source::FrameSource;
use crate::{BYTES_PER_FRAME, FRAMES_PER_PACKET};

/// How far behind the present the stream may fall before it begins anew.
pub const GIVE_UP: Hns = 50 * MILLISECOND;
/// The most transfers kept waiting. The host keeps a handful; past this it is no USB host.
pub const MAX_PENDING: usize = 256;

/// A transfer waiting for its time.
#[derive(Debug)]
struct Transfer {
    seqnum: u32,
    packets: Vec<IsoPacket>,
    timing: Timing,
}

/// How a control request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Granted, with this many bytes transferred.
    Done(usize),
    /// Refused.
    Stalled,
}

/// What became of an isochronous transfer that came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queued {
    Waiting {
        timing: Timing,
        /// Transfers waiting, this one included.
        depth: usize,
        /// The stream began, or began anew, with this one.
        anchored: bool,
    },
    /// Refused at once: the microphone is closed, or the endpoint is not the microphone's.
    Stalled,
}

/// An isochronous transfer that has been answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answered {
    pub seqnum: u32,
    pub timing: Timing,
    pub packets: usize,
    /// Frames sent, and how many of them the source had.
    pub frames: usize,
    pub frames_there: usize,
    pub start_frame: i32,
    /// Transfers still waiting.
    pub depth: usize,
    /// The moment the answer was built.
    pub at: Hns,
}

/// The host has more transfers waiting than any host would.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("more than {MAX_PENDING} transfers waiting")]
pub struct TooMany;

/// The device (module docs).
#[derive(Debug)]
pub struct Device {
    descriptors: Descriptors,
    record: DeviceRecord,
    start_frame: StartFrame,
    configuration: u8,
    /// The streaming interface's alternate setting: 1 is the open microphone.
    setting: u8,
    /// The host has chosen a setting since the device was last reset. Until it has, transfers
    /// alone say that the microphone is open: the choice only reaches us through the driver's
    /// filter, and one that keeps it to itself must not cost the sound.
    setting_told: bool,
    pending: VecDeque<Transfer>,
    /// Packet lists of answered transfers, for the next ones: the pacing thread frees nothing.
    spare: Vec<Vec<IsoPacket>>,
    /// The latest transfers dropped without an answer when the microphone was closed; a
    /// cancellation may still follow.
    dropped: VecDeque<u32>,
    /// The end of the last transfer given a time. `None` when no stream runs.
    cursor: Option<Hns>,
    stream_start: Hns,
    bus_offset: Hns,
}

impl Device {
    #[must_use]
    pub fn new(identity: &Identity, start_frame: StartFrame) -> Self {
        Self {
            descriptors: Descriptors::new(identity),
            record: DeviceRecord {
                vendor: identity.vendor,
                product: identity.product,
                release: identity.release,
                interfaces: INTERFACES,
            },
            start_frame,
            configuration: 0,
            setting: 0,
            setting_told: false,
            pending: VecDeque::with_capacity(MAX_PENDING),
            spare: Vec::with_capacity(MAX_PENDING),
            dropped: VecDeque::with_capacity(MAX_PENDING),
            cursor: None,
            stream_start: 0,
            bus_offset: 0,
        }
    }

    /// The device as the answer to an import describes it.
    #[must_use]
    pub const fn record(&self) -> &DeviceRecord {
        &self.record
    }

    /// Whether the host has the microphone open.
    #[must_use]
    pub fn streaming(&self) -> bool {
        self.setting == 1 || (!self.setting_told && !self.pending.is_empty())
    }

    /// The streaming interface's alternate setting.
    #[must_use]
    pub const fn setting(&self) -> u8 {
        self.setting
    }

    /// When the next transfer is to be answered.
    #[must_use]
    pub fn next_due(&self) -> Option<Hns> {
        self.pending.front().map(|transfer| transfer.timing.due)
    }

    /// A packet list to read the next transfer's descriptors into.
    #[must_use]
    pub fn spare_packets(&mut self) -> Vec<IsoPacket> {
        self.spare.pop().unwrap_or_default()
    }

    fn recycle(&mut self, packets: Vec<IsoPacket>) {
        // Within the capacity it was made with, or not at all.
        if self.spare.len() < self.spare.capacity() {
            self.spare.push(packets);
        }
    }

    /// Everything waiting belongs to a stream that is over: it is dropped and not answered.
    fn end_stream(&mut self) {
        while let Some(transfer) = self.pending.pop_front() {
            if self.dropped.len() == MAX_PENDING {
                self.dropped.pop_front();
            }
            self.dropped.push_back(transfer.seqnum);
            self.recycle(transfer.packets);
        }
        self.cursor = None;
    }

    fn reset(&mut self) {
        self.end_stream();
        self.setting = 0;
        self.setting_told = false;
    }

    /// A transfer that is not isochronous: a request to the control endpoint, answered at once. Any
    /// other endpoint stalls. An outbound transfer's data has been read and dropped: no request
    /// that is granted has any.
    pub fn control(&mut self, submit: &Submit, out: &mut Vec<u8>) -> Control {
        let room = submit.length.min(usize::from(submit.setup.length));
        let single;
        let answer: Option<&[u8]> = if submit.endpoint == 0 {
            match self.request(submit.setup) {
                Request::Descriptor(value) => self.descriptors.get(value),
                Request::Bytes(bytes, length) => {
                    single = bytes;
                    Some(&single[..length])
                }
                Request::Refused => None,
            }
        } else {
            None
        };
        // A host reading where there is nothing to read, or the other way round, is refused.
        let answer = answer.filter(|_| submit.inbound == (submit.setup.request_type & 0x80 != 0));
        if let Some(bytes) = answer {
            let bytes = &bytes[..bytes.len().min(room)];
            let transferred = if submit.inbound {
                bytes.len()
            } else {
                submit.length
            };
            proto::ret_submit(out, submit.seqnum, 0, transferred, bytes);
            Control::Done(transferred)
        } else {
            proto::ret_submit(out, submit.seqnum, STATUS_STALL, 0, &[]);
            Control::Stalled
        }
    }

    /// Carry a request out, and say what answers it.
    fn request(&mut self, setup: Setup) -> Request {
        const DONE: Request = Request::Bytes([0; 2], 0);
        let Setup {
            request_type,
            request,
            value,
            index,
            ..
        } = setup;
        match (request_type, request) {
            // GET_DESCRIPTOR
            (0x80, 0x06) => Request::Descriptor(value),
            // GET_STATUS of the device, an interface, an endpoint: nothing to report.
            (0x80..=0x82, 0x00) => Request::Bytes([0; 2], 2),
            // GET_CONFIGURATION
            (0x80, 0x08) => Request::Bytes([self.configuration, 0], 1),
            // SET_CONFIGURATION: the one there is, or none.
            (0x00, 0x09) if value <= 1 => {
                self.reset();
                self.configuration = value.to_le_bytes()[0];
                DONE
            }
            // GET_INTERFACE
            (0x81, 0x0A) if index == 0 => Request::Bytes([0; 2], 1),
            (0x81, 0x0A) if index == u16::from(STREAMING_INTERFACE) => {
                Request::Bytes([self.setting, 0], 1)
            }
            // SET_INTERFACE: the control interface has one setting, the streaming one two.
            (0x01, 0x0B) if index == 0 && value == 0 => DONE,
            (0x01, 0x0B) if index == u16::from(STREAMING_INTERFACE) && value <= 1 => {
                // Also when the setting stays: what waits belongs to the choice before.
                self.end_stream();
                self.setting = value.to_le_bytes()[0];
                self.setting_told = true;
                DONE
            }
            // CLEAR_FEATURE of an endpoint's halt.
            (0x02, 0x01) if value == 0 => DONE,
            // SET_FEATURE of a port's reset: the driver's way of telling a device to start over.
            (0x23, 0x03) if value == 4 => {
                self.reset();
                DONE
            }
            // The audio class's requests (0x21, 0x22, 0xA1, 0xA2) among all others: the
            // descriptors name nothing that could be set.
            _ => Request::Refused,
        }
    }

    /// An isochronous transfer: it waits for its time, or stalls when the microphone is closed.
    ///
    /// # Errors
    /// When too many are waiting already.
    pub fn isochronous(
        &mut self,
        submit: &Submit,
        packets: Vec<IsoPacket>,
        clock: &dyn Clock,
        out: &mut Vec<u8>,
    ) -> Result<Queued, TooMany> {
        let open = self.setting == 1 || !self.setting_told;
        if !(submit.inbound && submit.endpoint == ENDPOINT && open) {
            proto::ret_iso_header(out, submit.seqnum, STATUS_STALL, 0, 0, packets.len());
            for packet in &packets {
                proto::ret_iso_descriptor(out, *packet, 0, STATUS_STALL);
            }
            self.recycle(packets);
            return Ok(Queued::Stalled);
        }
        if self.pending.len() == MAX_PENDING {
            return Err(TooMany);
        }
        let now = clock.now();
        let kept = self.cursor.filter(|cursor| *cursor >= now - GIVE_UP);
        let start = kept.unwrap_or(now);
        if kept.is_none() {
            self.bus_offset = bus_offset(clock);
        }
        if self.cursor.is_none() {
            self.stream_start = start;
        }
        // At most `MAX_ISO_PACKETS`.
        #[allow(clippy::cast_possible_wrap)]
        let due = start + packets.len() as Hns * MILLISECOND;
        self.cursor = Some(due);
        let timing = Timing {
            start,
            due,
            stream_start: self.stream_start,
            bus_offset: self.bus_offset,
            requested: submit.start_frame,
        };
        self.pending.push_back(Transfer {
            seqnum: submit.seqnum,
            packets,
            timing,
        });
        Ok(Queued::Waiting {
            timing,
            depth: self.pending.len(),
            anchored: kept.is_none(),
        })
    }

    /// Cancel the transfer `victim`. Answers whether it was still waiting.
    pub fn unlink(&mut self, seqnum: u32, victim: u32, out: &mut Vec<u8>) -> bool {
        let waiting = self
            .pending
            .iter()
            .position(|transfer| transfer.seqnum == victim);
        if let Some(transfer) = waiting.and_then(|at| self.pending.remove(at)) {
            // Time given to a transfer at the end of the queue that never happened is free again.
            // Without this, a stream that stops and starts would begin behind its own ghosts.
            let end = self.pending.back().map(|transfer| transfer.timing.due);
            self.cursor = end;
            self.recycle(transfer.packets);
        }
        let dropped = self.dropped.iter().position(|seqnum| *seqnum == victim);
        if let Some(at) = dropped {
            self.dropped.remove(at);
        }
        let unanswered = waiting.is_some() || dropped.is_some();
        let status = if unanswered { STATUS_UNLINKED } else { 0 };
        proto::ret_unlink(out, seqnum, status);
        waiting.is_some()
    }

    /// Answer the first waiting transfer if its time has come. Allocates nothing once `out` has
    /// grown to the host's transfers.
    pub fn answer_due(
        &mut self,
        clock: &dyn Clock,
        source: &mut dyn FrameSource,
        out: &mut Vec<u8>,
    ) -> Option<Answered> {
        let now = clock.now();
        if self.next_due()? > now {
            return None;
        }
        let Transfer {
            seqnum,
            packets,
            timing,
        } = self.pending.pop_front()?;
        let frames_in = |packet: &IsoPacket| {
            let room = usize::try_from(packet.length).unwrap_or(usize::MAX) / BYTES_PER_FRAME;
            room.min(FRAMES_PER_PACKET)
        };
        let frames = packets.iter().map(frames_in).sum::<usize>();
        let start_frame = self.start_frame.of(&timing, clock);
        proto::ret_iso_header(
            out,
            seqnum,
            0,
            frames * BYTES_PER_FRAME,
            start_frame,
            packets.len(),
        );
        let mut frames_there = 0;
        for packet in &packets {
            let mut samples = [[0; 2]; FRAMES_PER_PACKET];
            let samples = &mut samples[..frames_in(packet)];
            frames_there += source.pull(samples);
            for sample in samples.as_flattened() {
                out.extend_from_slice(&sample.to_le_bytes());
            }
        }
        for packet in &packets {
            // At most 192.
            #[allow(clippy::cast_possible_truncation)]
            let actual = (frames_in(packet) * BYTES_PER_FRAME) as u32;
            proto::ret_iso_descriptor(out, *packet, actual, 0);
        }
        source.answered();
        let answered = Answered {
            seqnum,
            timing,
            packets: packets.len(),
            frames,
            frames_there,
            start_frame,
            depth: self.pending.len(),
            at: now,
        };
        self.recycle(packets);
        Some(answered)
    }
}

/// What answers a control request.
enum Request {
    /// The descriptor of this type and index, if there is one.
    Descriptor(u16),
    /// The first so many of these bytes; none for a request that only does something.
    Bytes([u8; 2], usize),
    Refused,
}

#[cfg(test)]
mod tests;
