//! The far-end / presence / drift building blocks shared by the Windows microphone lane and the
//! capture APO ("CrossFX microphone", design rev 4 §6.4, plan W12-A).
//!
//! These modules were moved out of `crossfx-audio`'s WASAPI backend so the render-free capture APO
//! (which links this crate, not `crossfx-audio`) can use the same tested `FarFifo`, `PacketClock`,
//! `DriftControl`, `FrameRing`, `Presence` and `FarFeed`. `crossfx-audio` keeps thin re-export
//! shims in `wasapi::{ring,far_end,presence}` so the lane code and its tests stay where they were.
//!
//! Fallible constructors ([`ring::FrameRing::try_new`], [`far_end::FarFifo::try_new`],
//! [`presence::Presence::try_new`]) use `try_reserve_exact` so the capture APO's non-RT lock can
//! refuse an allocation failure (`out_of_memory`) instead of aborting `audiodg.exe`; the lane keeps
//! its infallible `new` wrappers.

#![allow(missing_docs)]

pub mod far_end;
pub mod presence;
pub mod ring;

use std::time::Duration;

/// The buffer setting's quantum (`crossfx-audio`'s default: 512 frames at 48 kHz).
pub const DEFAULT_QUANTUM_FRAMES: u32 = 512;
/// The largest quantum the lanes accept (frames).
pub const MAX_QUANTUM_FRAMES: usize = 2048;
/// The nominal sample rate the quantum is expressed at.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

/// `Vec` of `len` clones of `value`, with the allocation fallible.
#[allow(clippy::result_unit_err)]
pub fn try_filled<T: Clone>(len: usize, value: T) -> Result<Vec<T>, ()> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| ())?;
    out.resize(len, value);
    Ok(out)
}

/// A `Vec` of `len` zeros of `T`, with the allocation fallible.
#[allow(clippy::result_unit_err)]
pub fn try_zeroed<T: Default>(len: usize) -> Result<Vec<T>, ()> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| ())?;
    out.resize_with(len, T::default);
    Ok(out)
}

/// `quiet_after` in seconds for a far end of `rate` whose packets are `packet` frames: the
/// lane's rule (two packets, at least 20 ms) parameterised by the caller (the capture APO has no
/// `DeviceDirection`).
pub fn quiet_after_seconds(packet: usize, rate: u32) -> f64 {
    let rate = rate.max(1) as f64;
    let packet_s = packet.max(1) as f64 / rate;
    let _ = Duration::from_secs_f64(packet_s);
    (2.0 * packet_s).max(0.020)
}
