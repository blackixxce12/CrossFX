//! Whether the microphone is captured RAW: without Windows' own capture processing — the
//! endpoint's effects, Voice Clarity among them (the owner's answer of 2026-11-23, «Сразу RAW»).
//!
//! In 1.0 the microphone was opened in shared mode with no client properties, that is in
//! category Other, and Windows' processing ran in front of CrossFX's voice chain; Windows runs it
//! in Other too, so only RAW avoids it. Since 1.1 the microphone's own capture stream is opened
//! RAW wherever the endpoint says it supports it (`PKEY_Devices_AudioDevice_RawProcessingSupported`,
//! a `VT_BOOL`; absent or unreadable is unsupported): `IAudioClient2::SetClientProperties` with
//! `AUDCLNT_STREAMOPTIONS_RAW` in the same category, before `Initialize`, and the mix format and
//! period read after it, since the raw format may differ (the stream's own negotiation and the
//! lane's resampling take what comes). Where the endpoint does not support it, or setting it or
//! opening the RAW stream fails, the microphone is opened as in 1.0, and the log says which. The
//! far end's loopback, the cable and the output lane are untouched, and an application that
//! records the microphone itself still gets Windows' processing: RAW is per stream.
//!
//! For the echo canceller this means that nothing of Windows' — no suppressor, no gain control —
//! stands in front of AEC3, which then sees the echo path as the room and the device make it. The
//! level can be lower than with Windows' gain and the room's noise higher, and nothing follows
//! the input level to make that up: the voice preset's makeup is a fixed gain, and a calibration
//! made in 1.0 was measured on Windows' processed signal. The user raises the preset's makeup
//! gain or calibrates again (Settings > Microphone > Calibrate microphone…), as the docs say.
//!
//! The decision is pure ([`open_microphone`]), so that the tests drive it without devices:
//! `super::com::CaptureStream::open` hands it the property's reading and the two ways to open.

use std::fmt::Display;

/// What the endpoint's property store says of RAW (`PKEY_Devices_AudioDevice_RawProcessingSupported`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawSupport {
    /// `VT_BOOL`, true.
    Supported,
    /// `VT_BOOL`, false.
    Unsupported,
    /// The store has no such property (`VT_EMPTY`): unsupported.
    Absent,
    /// The store or the value cannot be read, or is of another type: unsupported.
    Unreadable,
}

/// The property's value as the store gave it, its type told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyValue {
    /// `VT_EMPTY`: the store has no such property.
    Empty,
    /// `VT_BOOL`, and its value.
    Bool(bool),
    /// Any other type.
    Other,
}

impl RawSupport {
    /// What a read of the property says: `None` when the store, or the value in it, could not be
    /// read at all.
    pub(crate) const fn of(read: Option<PropertyValue>) -> Self {
        match read {
            Some(PropertyValue::Bool(true)) => Self::Supported,
            Some(PropertyValue::Bool(false)) => Self::Unsupported,
            Some(PropertyValue::Empty) => Self::Absent,
            Some(PropertyValue::Other) | None => Self::Unreadable,
        }
    }
}

/// Why the microphone was opened with Windows' processing, as in 1.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotRaw {
    /// The endpoint says it does not support RAW.
    Unsupported,
    /// The endpoint says nothing of RAW.
    Absent,
    /// What the endpoint says of RAW cannot be read.
    Unreadable,
    /// `SetClientProperties` refused the RAW properties.
    PropertiesRefused,
    /// The properties were taken, but the RAW stream would not open.
    OpenRefused,
}

impl NotRaw {
    /// Why, for the log.
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Unsupported => "the device does not support RAW",
            Self::Absent => "the device says nothing of RAW",
            Self::Unreadable => "the device's RAW support cannot be read",
            Self::PropertiesRefused => "the device refused the RAW properties",
            Self::OpenRefused => "the device would not open a RAW stream",
        }
    }
}

/// How the microphone's capture stream was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MicCapture {
    /// RAW: without Windows' own processing.
    Raw,
    /// With Windows' own processing, as in 1.0, and why.
    Processed(NotRaw),
}

impl MicCapture {
    pub(crate) const fn is_raw(self) -> bool {
        matches!(self, Self::Raw)
    }
}

/// Why an attempt at a RAW stream gave none.
#[derive(Debug)]
pub(crate) enum RawRefusal<E> {
    /// `SetClientProperties` failed (or the client has no `IAudioClient2`).
    Properties(E),
    /// The properties were set; the stream did not open.
    Open(E),
}

/// Open the microphone of endpoint `id` RAW where `support` says it can be, with `raw`, and
/// otherwise — or when `raw` fails — as in 1.0, with `processed`. The log says which, once.
///
/// A RAW stream refused because another application holds the microphone in exclusive mode
/// (`held`) is not tried again as in 1.0: that open would only be refused again, and the lane backs
/// off on the first refusal (the driver design §4.6, item 2).
///
/// # Errors
/// `processed`'s error, when the microphone cannot be opened either way.
pub(crate) fn open_microphone<T, E: Display>(
    id: &str,
    support: RawSupport,
    raw: impl FnOnce() -> Result<T, RawRefusal<E>>,
    processed: impl FnOnce() -> Result<T, E>,
    held: impl Fn(&E) -> bool,
) -> Result<(T, MicCapture), E> {
    let why = match support {
        RawSupport::Supported => match raw() {
            Ok(stream) => {
                log::info!("{id}: microphone captured RAW, without Windows' own processing");
                return Ok((stream, MicCapture::Raw));
            }
            Err(RawRefusal::Properties(error)) => {
                log::info!("{id}: RAW properties refused ({error})");
                NotRaw::PropertiesRefused
            }
            Err(RawRefusal::Open(error)) if held(&error) => return Err(error),
            Err(RawRefusal::Open(error)) => {
                log::info!("{id}: no RAW stream ({error})");
                NotRaw::OpenRefused
            }
        },
        RawSupport::Unsupported => NotRaw::Unsupported,
        RawSupport::Absent => NotRaw::Absent,
        RawSupport::Unreadable => NotRaw::Unreadable,
    };
    let stream = processed()?;
    log::info!(
        "{id}: microphone captured with Windows' own processing, as in 1.0: {}",
        why.reason()
    );
    Ok((stream, MicCapture::Processed(why)))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// The refusal the tests call an exclusive hold.
    const HELD: &str = "held";

    /// Run [`open_microphone`] with `support`, a RAW attempt answering `raw` and a 1.0 open
    /// answering `processed`; count the calls of each.
    fn decide(
        support: RawSupport,
        raw: Result<&'static str, RawRefusal<&'static str>>,
        processed: Result<&'static str, &'static str>,
    ) -> (Result<(&'static str, MicCapture), &'static str>, u32, u32) {
        let (raws, processeds) = (Cell::new(0), Cell::new(0));
        let outcome = open_microphone(
            "{mic}",
            support,
            || {
                raws.set(raws.get() + 1);
                raw
            },
            || {
                processeds.set(processeds.get() + 1);
                processed
            },
            |error: &&str| *error == HELD,
        );
        (outcome, raws.get(), processeds.get())
    }

    #[test]
    fn only_a_true_vt_bool_says_raw_is_supported() {
        assert_eq!(
            RawSupport::of(Some(PropertyValue::Bool(true))),
            RawSupport::Supported
        );
        assert_eq!(
            RawSupport::of(Some(PropertyValue::Bool(false))),
            RawSupport::Unsupported
        );
        assert_eq!(
            RawSupport::of(Some(PropertyValue::Empty)),
            RawSupport::Absent
        );
        assert_eq!(
            RawSupport::of(Some(PropertyValue::Other)),
            RawSupport::Unreadable
        );
        assert_eq!(RawSupport::of(None), RawSupport::Unreadable);
    }

    #[test]
    fn a_device_that_supports_raw_is_captured_raw_and_nothing_else_is_tried() {
        let (outcome, raws, processeds) = decide(RawSupport::Supported, Ok("raw"), Ok("processed"));
        assert_eq!(outcome, Ok(("raw", MicCapture::Raw)));
        assert!(MicCapture::Raw.is_raw());
        assert_eq!((raws, processeds), (1, 0));
    }

    #[test]
    fn a_device_that_does_not_say_yes_is_opened_as_in_1_0_without_trying_raw() {
        for (support, why) in [
            (RawSupport::Unsupported, NotRaw::Unsupported),
            (RawSupport::Absent, NotRaw::Absent),
            (RawSupport::Unreadable, NotRaw::Unreadable),
        ] {
            let (outcome, raws, processeds) = decide(support, Ok("raw"), Ok("processed"));
            assert_eq!(
                outcome,
                Ok(("processed", MicCapture::Processed(why))),
                "{support:?}"
            );
            assert!(!MicCapture::Processed(why).is_raw());
            assert_eq!((raws, processeds), (0, 1), "{support:?}");
        }
    }

    #[test]
    fn a_raw_attempt_that_fails_falls_back_to_1_0_and_says_why() {
        let (outcome, raws, processeds) = decide(
            RawSupport::Supported,
            Err(RawRefusal::Properties("E_NOINTERFACE")),
            Ok("processed"),
        );
        assert_eq!(
            outcome,
            Ok((
                "processed",
                MicCapture::Processed(NotRaw::PropertiesRefused)
            ))
        );
        assert_eq!((raws, processeds), (1, 1));
        let (outcome, raws, processeds) = decide(
            RawSupport::Supported,
            Err(RawRefusal::Open("AUDCLNT_E_UNSUPPORTED_FORMAT")),
            Ok("processed"),
        );
        assert_eq!(
            outcome,
            Ok(("processed", MicCapture::Processed(NotRaw::OpenRefused)))
        );
        assert_eq!((raws, processeds), (1, 1));
    }

    /// T-U13's RAW row (the driver design §4.6, item 2): a microphone held in exclusive mode is
    /// opened once, never again as in 1.0, and its hold is the error.
    #[test]
    fn a_raw_open_refused_by_an_exclusive_hold_is_not_tried_again_as_in_1_0() {
        let (outcome, raws, processeds) = decide(
            RawSupport::Supported,
            Err(RawRefusal::Open(HELD)),
            Ok("processed"),
        );
        assert_eq!(outcome, Err(HELD));
        assert_eq!((raws, processeds), (1, 0));
        // Refused properties are no hold: the 1.0 open is still tried (and meets the hold itself).
        let (outcome, raws, processeds) = decide(
            RawSupport::Supported,
            Err(RawRefusal::Properties("E_NOINTERFACE")),
            Err(HELD),
        );
        assert_eq!(outcome, Err(HELD));
        assert_eq!((raws, processeds), (1, 1));
    }

    #[test]
    fn a_microphone_that_will_not_open_either_way_gives_the_1_0_open_s_error() {
        let (outcome, ..) = decide(
            RawSupport::Supported,
            Err(RawRefusal::Open("in use")),
            Err("AUDCLNT_E_DEVICE_IN_USE"),
        );
        assert_eq!(outcome, Err("AUDCLNT_E_DEVICE_IN_USE"));
        let (outcome, raws, _) = decide(RawSupport::Absent, Ok("raw"), Err("gone"));
        assert_eq!(outcome, Err("gone"));
        assert_eq!(raws, 0);
    }

    #[test]
    fn every_reason_reads_as_its_own_line() {
        let reasons = [
            NotRaw::Unsupported,
            NotRaw::Absent,
            NotRaw::Unreadable,
            NotRaw::PropertiesRefused,
            NotRaw::OpenRefused,
        ]
        .map(NotRaw::reason);
        let distinct: std::collections::BTreeSet<_> = reasons.iter().collect();
        assert_eq!(distinct.len(), reasons.len());
    }
}
