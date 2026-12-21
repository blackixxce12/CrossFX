//! Why a temporary RAW microphone capture could not be opened for a measurement (K5, design
//! §5.1): the platform capture workers (`wasapi/measure.rs` and `engine/measure.rs`) report one
//! of these to the shared `measure_session` workflow, which maps it to the wizard's closed
//! refusal (`MeasureRefusal::MicNotRaw` or `NoCapture`). The live capture paths belong to the
//! engines and `measure_session`; no separate capture service is built here.

/// Why a RAW capture source could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum CaptureError {
    /// No such microphone, or it disappeared.
    NoDevice,
    /// The endpoint does not support RAW capture.
    RawUnsupported,
    /// RAW was asked for but the stream fell back to the processed format.
    #[allow(dead_code)]
    ProcessedFallback,
    /// The endpoint is busy.
    Busy,
    /// The platform does not provide the source in this build.
    Unsupported,
}
