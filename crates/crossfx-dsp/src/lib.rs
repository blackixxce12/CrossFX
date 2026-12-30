//! The original FxSound's DSP engine, ported to Rust for CrossFX.
//!
//! Nothing in this crate allocates, locks or blocks once constructed: every buffer it needs is
//! sized at construction time from the maximum format it will be asked to handle. That is the
//! contract the PipeWire process callback depends on.

#![forbid(unsafe_code)]

pub mod analysis;
pub mod biquad;
pub mod calibrated;
pub mod correction;
pub mod effects;
pub mod engine;
pub mod eq;
pub mod full_range;
pub mod hearing;
pub mod input;
pub mod leveller;
pub mod measure;
pub mod preset;
pub mod probe;
pub mod room;
pub mod side_eq;
pub mod smooth;
pub mod soft_stop;
pub mod speakers;
pub mod spectrum;
pub mod subwoofer;
pub mod tuning;

pub use biquad::{BiquadCoeffs, Real, Section, cascade_db, magnitude};
pub use effects::{Chain, Effect};
pub use engine::{ChannelSide, Engine};
pub use eq::GraphicEq;
pub use input::{AudioProcessor, ChainSpec, InputChain, InputEngine};
pub use leveller::VolumeLeveller;
pub use spectrum::SpectrumAnalyser;
