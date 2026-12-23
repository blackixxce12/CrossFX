//! A virtual USB microphone for Windows without a driver of our own: a USB Audio Class 1 device,
//! implemented in user mode, served over USB/IP on the loopback interface to the virtual host
//! controller of usbip-win2 (<https://github.com/vadimgrn/usbip-win2>). Windows sees an ordinary
//! USB microphone and drives it with its own `usbaudio.sys`.
//!
//! ```text
//! FrameSource ──► server: paced ISO thread ──► TCP 127.0.0.1 ──► usbip-win2 ──► usbaudio.sys
//!                         ▲ performance counter
//! ```
//!
//! * [`proto`] — USB/IP 1.1.1, parsing and building, without any input or output;
//! * [`descriptors`] — what the device says it is;
//! * [`device`] — the device itself, a state machine over time stamps it is given: the control
//!   endpoint, the alternate setting, the queue of isochronous transfers and their cancellation;
//! * [`clock`] — the time everything is paced by, and the frame number reported to the driver;
//! * [`source`] — where the samples come from: a trait, a lock-free ring and a test tone;
//! * [`server`] — the socket, the reading thread and the pacing thread;
//! * [`vhci`] — the driver's IOCTL structures, and on Windows the calls;
//! * `session` (Windows) — one attached microphone, from the attach to an orderly detach;
//! * [`check`] — the analysis of a recording of the test tone, for `examples/usbmic-check.rs`.
//!
//! Everything but the driver's calls is plain Rust that is tested on every target, a stand-in for
//! the host controller included (`tests/fake_vhci.rs`).
//!
//! # Trust
//!
//! The server listens on 127.0.0.1 alone, on a port Windows picks, only until the one import it is
//! there for. The microphone's sound must not go to another program that connects first, so on
//! Windows the peer has to be the kernel ([`server::PeerPolicy::Kernel`]). Every length from the
//! wire is bounded before anything is allocated for it.

#![deny(unsafe_code)]

pub mod check;
pub mod clock;
pub mod descriptors;
pub mod device;
#[cfg(windows)]
mod os;
pub mod proto;
pub mod server;
#[cfg(windows)]
pub mod session;
pub mod source;
pub mod vhci;

pub use clock::{Clock, Hns, StartFrame, SystemClock};
pub use descriptors::Identity;
pub use source::{Frame, FrameSource};

/// The one rate the microphone runs at, in hertz.
pub const RATE: u32 = 48_000;
/// Frames in one isochronous packet: a packet is one millisecond of the bus.
pub const FRAMES_PER_PACKET: usize = 48;
/// Bytes in one frame: two channels of 16 bits.
pub const BYTES_PER_FRAME: usize = 4;
