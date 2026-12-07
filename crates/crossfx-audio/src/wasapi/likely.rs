//! Which device the user most likely hears, when nothing says so.
//!
//! The first start beside the original FxSound finds the default on a virtual device and remembers
//! nothing: the lane's choice is blind (`super::Lane::blind`), and "the first endpoint there is"
//! was once a USB microphone's headphone jack. The guess made instead, read-only, goes by, in this
//! order ([`order`]):
//!
//! 1. the real endpoint a running original FxSound holds a render session on, one that plays first;
//! 2. the communications default, when it is a real device;
//! 3. the endpoint Windows last used as a default, by the `Role:N` values it keeps in the
//!    registry ([`time`]);
//! 4. the kind of endpoint ([`Kind`]).
//!
//! The device list goes to the app in the same order, which is the order its first priority list
//! takes them in. Of recording devices only the second and the third say anything.

use std::cmp::Reverse;

use crossfx_core::DeviceDirection;

use super::endpoints::Endpoint;
use crate::devices::FormFactor;

/// The container of everything built into the computer, which says nothing about one device.
const COMPUTER: &str = "00000000-0000-0000-FFFF-FFFFFFFFFFFF";

/// The buses a computer's own audio codec is on.
const BUILT_IN: [&str; 4] = ["HDAUDIO", "INTELAUDIO", "SOUNDWIRE", "ACPI"];

/// What is known of one endpoint beside its own properties.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Evidence {
    /// The original FxSound's render session here: it plays (`Some(true)`), or is only open.
    pub(crate) original: Option<bool>,
    /// The communications default of its direction.
    pub(crate) communications: bool,
    /// When Windows last used it as a default ([`time`]).
    pub(crate) last_default: Option<u64>,
}

/// How likely an endpoint's kind is the one the user listens to, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// The computer's own speakers and headphones.
    BuiltIn,
    /// Other speakers, headphones and headsets.
    Speakers,
    /// Line-outs, display audio, digital outputs and whatever says nothing of itself.
    Other,
    /// An output of something that is a microphone too: the headphone jack of a USB one.
    BesideAMicrophone,
}

/// The [`Kind`] of the playback endpoint `endpoint` among `all`.
pub(crate) fn kind(endpoint: &Endpoint, all: &[Endpoint]) -> Kind {
    let heard = matches!(
        endpoint.form_factor(),
        FormFactor::Speakers | FormFactor::Headphones | FormFactor::Headset
    );
    let bus = endpoint.enumerator.trim().to_ascii_uppercase();
    let built_in = BUILT_IN.contains(&bus.as_str());
    let beside = endpoint.container.as_deref().is_some_and(|container| {
        !container
            .trim_matches(['{', '}'])
            .eq_ignore_ascii_case(COMPUTER)
            && all.iter().any(|other| {
                other.direction == DeviceDirection::Input
                    && other.container.as_deref() == Some(container)
            })
    });
    match (heard, built_in) {
        (true, true) => Kind::BuiltIn,
        (_, false) if beside => Kind::BesideAMicrophone,
        (true, false) => Kind::Speakers,
        (false, _) => Kind::Other,
    }
}

/// The endpoints of `direction`, the likeliest to be the user's first (module docs): a virtual one
/// after every real one, equals by name.
pub(crate) fn order(
    endpoints: &[Endpoint],
    direction: DeviceDirection,
    mut evidence: impl FnMut(&Endpoint) -> Evidence,
) -> Vec<String> {
    let mut ranked: Vec<_> = endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == direction)
        .map(|endpoint| {
            let known = if endpoint.virtual_kind().is_some() {
                Evidence::default()
            } else {
                evidence(endpoint)
            };
            let kind = match direction {
                DeviceDirection::Output => kind(endpoint, endpoints),
                DeviceDirection::Input => Kind::Other,
            };
            let key = (
                endpoint.virtual_kind().is_some(),
                Reverse(known.original.map(u8::from)),
                !known.communications,
                Reverse(known.last_default),
                kind,
                endpoint.label().to_owned(),
            );
            (key, endpoint.id.clone())
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(_, id)| id).collect()
}

/// A `Role:N` value's bytes as a time that can be compared: a `SYSTEMTIME`, as Windows 10 writes
/// it. Undocumented, so whatever does not read as a plausible one is `None`.
pub(crate) fn time(bytes: &[u8]) -> Option<u64> {
    let (words, []) = bytes.as_chunks::<2>() else {
        return None;
    };
    let words: Vec<u64> = words
        .iter()
        .map(|word| u64::from(u16::from_le_bytes(*word)))
        .collect();
    // The year, the month, the day of the week, the day, the hour, the minute, the second and the
    // millisecond.
    let &[year, month, weekday, day, hour, minute, second, milli] = words.as_slice() else {
        return None;
    };
    let plausible = (2006..2100).contains(&year)
        && (1..=12).contains(&month)
        && weekday < 7
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60
        && milli < 1000;
    plausible.then(|| {
        [
            (13, month),
            (32, day),
            (24, hour),
            (60, minute),
            (60, second),
            (1000, milli),
        ]
        .into_iter()
        .fold(year, |time, (size, part)| time * size + part)
    })
}

#[cfg(test)]
mod tests {
    use super::super::endpoints::tests::{IN, OUT, cable, endpoint, fxsound, microphone, speakers};
    use super::*;

    /// A USB microphone's headphone jack, and the microphone.
    fn fifine() -> [Endpoint; 2] {
        [
            (
                OUT,
                "{0.0.0.00000000}.{jack}",
                "Динамики (2- USB Microphone)",
                1,
            ),
            (
                IN,
                "{0.0.1.00000000}.{usb-mic}",
                "Микрофон (2- USB Microphone)",
                4,
            ),
        ]
        .map(|(direction, id, name, form)| Endpoint {
            enumerator: "USB".to_owned(),
            container: Some("{usb-mic}".to_owned()),
            form_factor: Some(form),
            ..endpoint(id, direction, name, name, "2- USB Microphone")
        })
    }

    fn output(id: &str, bus: &str, form: u32) -> Endpoint {
        Endpoint {
            enumerator: bus.to_owned(),
            form_factor: Some(form),
            container: Some(format!("{{{id}}}")),
            ..endpoint(id, OUT, id, id, id)
        }
    }

    fn built_in(id: &str, form: u32) -> Endpoint {
        Endpoint {
            container: Some(COMPUTER.to_lowercase()),
            ..output(id, "HDAUDIO", form)
        }
    }

    fn machine() -> Vec<Endpoint> {
        let [jack, mic] = fifine();
        let laptop_mic = Endpoint {
            container: Some(COMPUTER.to_lowercase()),
            ..microphone()
        };
        let [cable_in, cable_out] = cable();
        vec![
            cable_in,
            cable_out,
            fxsound(),
            jack,
            mic,
            laptop_mic,
            output("a-usb-line", "USB", 2),
            output("b-hdmi", "HDAUDIO", 9),
            output("c-headset", "BTHENUM", 5),
            built_in("d-realtek", 1),
        ]
    }

    #[test]
    fn with_no_evidence_the_kind_of_endpoint_decides_and_a_microphone_s_jack_comes_last() {
        let all = machine();
        let order = order(&all, OUT, |_| Evidence::default());
        assert_eq!(
            order[..5],
            [
                "d-realtek",
                "c-headset",
                "a-usb-line",
                "b-hdmi",
                "{0.0.0.00000000}.{jack}"
            ]
        );
        assert_eq!(order.len(), 7, "the two virtual ones after them");
    }

    #[test]
    fn each_piece_of_evidence_beats_the_ones_after_it() {
        let all = machine();
        let first = |evidence: &dyn Fn(&Endpoint) -> Evidence| order(&all, OUT, evidence).remove(0);
        let old = |endpoint: &Endpoint| Evidence {
            last_default: match endpoint.id.as_str() {
                "a-usb-line" => Some(5),
                "b-hdmi" => Some(7),
                _ => None,
            },
            ..Evidence::default()
        };
        assert_eq!(first(&old), "b-hdmi");
        let calls = |endpoint: &Endpoint| Evidence {
            communications: endpoint.id == "c-headset",
            ..old(endpoint)
        };
        assert_eq!(first(&calls), "c-headset");
        let open = |endpoint: &Endpoint| Evidence {
            original: (endpoint.id == "a-usb-line").then_some(false),
            ..calls(endpoint)
        };
        assert_eq!(first(&open), "a-usb-line");
        let plays = |endpoint: &Endpoint| Evidence {
            original: match endpoint.id.as_str() {
                "a-usb-line" => Some(false),
                "{0.0.0.00000000}.{jack}" => Some(true),
                _ => None,
            },
            ..calls(endpoint)
        };
        assert_eq!(first(&plays), "{0.0.0.00000000}.{jack}");
        // Nothing makes a virtual endpoint a real one.
        let everything = |_: &Endpoint| Evidence {
            original: Some(true),
            communications: true,
            last_default: Some(9),
        };
        assert_eq!(first(&everything), "d-realtek");
    }

    #[test]
    fn recording_devices_keep_their_names_order_but_for_what_windows_used() {
        let all = machine();
        let plain = order(&all, IN, |_| Evidence::default());
        assert_eq!(plain.len(), 3);
        assert_eq!(plain[2], cable()[1].id);
        let last = plain[1].clone();
        let used = order(&all, IN, |endpoint| Evidence {
            last_default: (endpoint.id == last).then_some(1),
            ..Evidence::default()
        });
        assert_eq!(used[0], last);
    }

    #[test]
    fn the_speakers_of_the_fixtures_are_built_in() {
        assert_eq!(
            kind(&speakers(), &[speakers(), microphone()]),
            Kind::BuiltIn
        );
    }

    #[test]
    fn a_role_s_value_is_a_system_time_or_nothing() {
        let bytes = |words: [u16; 8]| words.map(u16::to_le_bytes).concat();
        let earlier = time(&bytes([2026, 12, 1, 7, 9, 30, 0, 999])).expect("a time");
        let later = time(&bytes([2026, 12, 1, 7, 10, 0, 0, 0])).expect("a time");
        assert!(earlier < later);
        for implausible in [
            [1601, 1, 1, 1, 0, 0, 0, 0],
            [2026, 13, 1, 7, 0, 0, 0, 0],
            [2026, 12, 1, 0, 0, 0, 0, 0],
            [2026, 12, 1, 7, 24, 0, 0, 0],
            [0; 8],
        ] {
            assert_eq!(time(&bytes(implausible)), None, "{implausible:?}");
        }
        assert_eq!(time(&[]), None);
        assert_eq!(time(&[1, 2, 3]), None);
        assert_eq!(time(&1559_u64.to_le_bytes()), None, "a counter is no time");
    }
}
