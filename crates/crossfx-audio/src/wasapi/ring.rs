//! Re-export shim: the ring, drift control and far-end/presence code lives in
//! `crossfx_aec::lane` so the capture APO can share it (W12-A). The lane's tests moved with it.
pub(crate) use crossfx_aec::lane::ring::*;
