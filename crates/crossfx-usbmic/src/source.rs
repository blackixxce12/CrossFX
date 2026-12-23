//! Where the microphone's samples come from: the trait the pacing thread pulls from, a ring
//! between two threads that takes no lock, and a test tone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// One frame: the left and the right sample.
pub type Frame = [i16; 2];

/// What the pacing thread takes the microphone's sound from, a packet's 48 frames at a time.
///
/// Called on a real-time thread, with the device's lock held: an implementation neither blocks nor
/// allocates.
pub trait FrameSource: Send {
    /// Fill `frames`, all of them, with silence for what is missing. Answers how many of them were
    /// there to be had.
    fn pull(&mut self, frames: &mut [Frame]) -> usize;

    /// The host opened the microphone, or closed it. While it is closed nothing is pulled.
    fn streaming(&mut self, _on: bool) {}

    /// A transfer has been answered: there is room for its frames again.
    fn answered(&mut self) {}
}

struct Shared {
    /// A frame to a word, so that the ring needs neither a lock nor `unsafe`.
    slots: Box<[AtomicU32]>,
    /// Frames ever written, and ever read. Neither wraps in the life of a machine.
    written: AtomicU64,
    read: AtomicU64,
    streaming: AtomicBool,
}

impl Shared {
    fn slot(&self, position: u64) -> &AtomicU32 {
        // The remainder is below the length, which is a `usize`.
        #[allow(clippy::cast_possible_truncation)]
        let index = (position % self.slots.len() as u64) as usize;
        &self.slots[index]
    }
}

/// The writing end of a [`ring`].
pub struct RingWriter(Arc<Shared>);

/// The reading end of a [`ring`], which is a [`FrameSource`].
pub struct RingReader(Arc<Shared>);

/// A ring of `capacity` frames between one writing and one reading thread. Neither end blocks,
/// allocates or takes a lock.
#[must_use]
pub fn ring(capacity: usize) -> (RingWriter, RingReader) {
    let shared = Arc::new(Shared {
        slots: (0..capacity.max(1)).map(|_| AtomicU32::new(0)).collect(),
        written: AtomicU64::new(0),
        read: AtomicU64::new(0),
        streaming: AtomicBool::new(false),
    });
    (RingWriter(Arc::clone(&shared)), RingReader(shared))
}

fn pack([left, right]: Frame) -> u32 {
    u32::from(left.cast_unsigned()) << 16 | u32::from(right.cast_unsigned())
}

fn unpack(word: u32) -> Frame {
    let [left_high, left_low, right_high, right_low] = word.to_be_bytes();
    [
        i16::from_be_bytes([left_high, left_low]),
        i16::from_be_bytes([right_high, right_low]),
    ]
}

impl RingWriter {
    /// Frames the ring holds when full.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.0.slots.len()
    }

    /// Frames written and not read yet.
    #[must_use]
    pub fn len(&self) -> usize {
        let written = self.0.written.load(Ordering::Relaxed);
        let held = written - self.0.read.load(Ordering::Acquire);
        // Never more than the capacity.
        usize::try_from(held).unwrap_or(usize::MAX)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the host has the microphone open.
    #[must_use]
    pub fn streaming(&self) -> bool {
        self.0.streaming.load(Ordering::Relaxed)
    }

    /// Write what there is room for, and say how many frames that was.
    pub fn push(&mut self, frames: &[Frame]) -> usize {
        let count = frames.len().min(self.capacity() - self.len());
        let written = self.0.written.load(Ordering::Relaxed);
        for (position, frame) in (written..).zip(&frames[..count]) {
            self.0.slot(position).store(pack(*frame), Ordering::Relaxed);
        }
        // Publishes the frames above to the reader's `Acquire`.
        self.0
            .written
            .store(written + count as u64, Ordering::Release);
        count
    }
}

impl FrameSource for RingReader {
    fn pull(&mut self, frames: &mut [Frame]) -> usize {
        let read = self.0.read.load(Ordering::Relaxed);
        let held = self.0.written.load(Ordering::Acquire) - read;
        let count = usize::try_from(held)
            .unwrap_or(usize::MAX)
            .min(frames.len());
        let (there, missing) = frames.split_at_mut(count);
        for (position, frame) in (read..).zip(there) {
            *frame = unpack(self.0.slot(position).load(Ordering::Relaxed));
        }
        missing.fill([0; 2]);
        // Gives the slots back to the writer, which sees this with its `Acquire`.
        self.0.read.store(read + count as u64, Ordering::Release);
        count
    }

    fn streaming(&mut self, on: bool) {
        self.0.streaming.store(on, Ordering::Relaxed);
    }
}

/// The test tone's frequency on the left, in hertz.
pub const TONE_LEFT: u32 = 1000;
/// And on the right. A packet is 48 frames, a whole turn of 1 kHz: a lost or repeated packet, the
/// likeliest fault of all, would leave no mark in the left channel. It turns this one by 2.5
/// degrees, and only a loss of a whole second is no turn at all.
pub const TONE_RIGHT: u32 = 1007;
/// The tone's amplitude: -20 dB of full scale.
pub const TONE_AMPLITUDE: f64 = 0.1;

/// The test tone: [`TONE_LEFT`] and [`TONE_RIGHT`] at [`TONE_AMPLITUDE`].
///
/// It is computed as it is pulled, so there is never too little of it: whatever is missing from a
/// recording got lost after the server.
#[derive(Debug, Clone, Default)]
pub struct Tone {
    /// The frame's place in the second, over which both frequencies come around whole.
    position: u32,
}

/// The tone's samples, from -1 to 1, at a place in the second.
#[must_use]
pub fn tone_at(position: u32) -> [f64; 2] {
    [TONE_LEFT, TONE_RIGHT].map(|frequency| {
        // The turn's fraction in whole numbers: no error adds up, however long it plays.
        let turn = u64::from(position) * u64::from(frequency) % u64::from(crate::RATE);
        #[allow(clippy::cast_precision_loss)]
        let turn = turn as f64 / f64::from(crate::RATE);
        TONE_AMPLITUDE * (turn * std::f64::consts::TAU).sin()
    })
}

impl FrameSource for Tone {
    fn pull(&mut self, frames: &mut [Frame]) -> usize {
        for frame in frames.iter_mut() {
            #[allow(clippy::cast_possible_truncation)] // A tenth of the range.
            let samples = tone_at(self.position).map(|sample| (sample * 32_767.0).round() as i16);
            *frame = samples;
            self.position = (self.position + 1) % crate::RATE;
        }
        frames.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_pack_and_unpack() {
        for frame in [[0, 0], [1, -1], [i16::MIN, i16::MAX], [-2, 300]] {
            assert_eq!(unpack(pack(frame)), frame);
        }
    }

    #[test]
    fn the_ring_keeps_the_order_and_says_what_is_missing() {
        let (mut writer, mut reader) = ring(5);
        assert_eq!(writer.capacity(), 5);
        assert!(writer.is_empty());
        assert_eq!(writer.push(&[[1, -1], [2, -2], [3, -3]]), 3);
        let mut out = [[9; 2]; 2];
        assert_eq!(reader.pull(&mut out), 2);
        assert_eq!(out, [[1, -1], [2, -2]]);
        // Around the end, and no more than there is room for.
        assert_eq!(writer.push(&[[4, 0], [5, 0], [6, 0], [7, 0], [8, 0]]), 4);
        assert_eq!(writer.len(), 5);
        assert_eq!(writer.push(&[[9, 9]]), 0);
        let mut out = [[9; 2]; 7];
        assert_eq!(reader.pull(&mut out), 5);
        assert_eq!(
            out,
            [[3, -3], [4, 0], [5, 0], [6, 0], [7, 0], [0, 0], [0, 0]]
        );
        assert_eq!(reader.pull(&mut out), 0);
        assert_eq!(out, [[0; 2]; 7]);
    }

    #[test]
    fn the_writer_sees_the_host_open_and_close_the_microphone() {
        let (writer, mut reader) = ring(1);
        assert!(!writer.streaming());
        reader.streaming(true);
        assert!(writer.streaming());
        reader.streaming(false);
        assert!(!writer.streaming());
    }

    #[test]
    fn two_threads_lose_and_invent_nothing() {
        const TOTAL: u32 = 200_000;
        let (mut writer, mut reader) = ring(97);
        let writing = std::thread::spawn(move || {
            let mut next = 0;
            while next < TOTAL {
                let end = (next + 31).min(TOTAL);
                let frames: Vec<Frame> = (next..end).map(unpack).collect();
                let pushed = writer.push(&frames);
                next += u32::try_from(pushed).expect("few");
                if pushed == 0 {
                    std::thread::yield_now();
                }
            }
        });
        let mut expected = 0;
        let mut out = [[0; 2]; 48];
        while expected < TOTAL {
            let count = reader.pull(&mut out);
            for frame in &out[..count] {
                assert_eq!(pack(*frame), expected);
                expected += 1;
            }
            if count == 0 {
                std::thread::yield_now();
            }
        }
        writing.join().expect("the writer");
    }

    #[test]
    fn the_tone_is_at_its_level_and_comes_around_after_a_second() {
        let mut tone = Tone::default();
        let mut second = vec![[0; 2]; crate::RATE as usize];
        assert_eq!(tone.pull(&mut second), second.len());
        for channel in 0..2 {
            let peak = second.iter().map(|frame| frame[channel]).max();
            assert!(matches!(peak, Some(3275..=3277)), "{peak:?}");
        }
        assert_eq!(second[..48].iter().map(|frame| frame[0]).max(), Some(3277));
        let mut again = vec![[0; 2]; 100];
        tone.pull(&mut again);
        assert_eq!(again, second[..100]);
        // A millisecond on, the left channel is where it was and the right one is not.
        assert_eq!(second[12][0], second[60][0]);
        assert_ne!(second[48][1], second[0][1]);
    }
}
