//! What the device says it is: a USB Audio Class 1 microphone at high speed, 48 kHz, two channels
//! of 16 bits, one asynchronous isochronous endpoint.
//!
//! Class 1 and not class 2: `usbaudio.sys` drives it, and a microphone of exactly this shape (the
//! DualSense's) is known to run through usbip-win2. High speed, because the driver's host
//! controller treats every USB 2 device as one, and rewrites the descriptors of a full-speed
//! device to suit; these are left as they are.
//!
//! There is no feature unit: Windows then does the endpoint's volume and mute itself, and the
//! device has no class requests to answer.

/// Bytes of one packet's worth of room at the endpoint: 48 frames, and one frame to spare for a
/// device whose clock runs ahead. This one never uses the spare.
pub const MAX_PACKET: u16 = 196;
/// The endpoint's number; its address, with the direction, is `0x81`.
pub const ENDPOINT: u8 = 1;
/// The streaming interface; interface 0 is the control interface.
pub const STREAMING_INTERFACE: u8 = 1;
/// Interfaces in the configuration.
pub const INTERFACES: u8 = 2;

const DEVICE: u8 = 1;
const CONFIGURATION: u8 = 2;
const STRING: u8 = 3;

/// Bytes of the whole configuration.
const CONFIGURATION_LEN: usize = 100;

/// Whose device it is. The vendor and product ids are the caller's to give, always: this library
/// has none of its own, so that a test id cannot end up in a release by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub vendor: u16,
    pub product: u16,
    /// The device's release number in binary-coded decimal, `0x0130` for 1.30.
    pub release: u16,
    pub manufacturer: String,
    /// The name Windows shows: "Microphone (*this*)".
    pub name: String,
    /// The serial number. The same one every time keeps the endpoint's ID, and with it what
    /// applications remember.
    pub serial: String,
}

/// The device's descriptors as they go over the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptors {
    device: [u8; 18],
    configuration: [u8; CONFIGURATION_LEN],
    strings: [Vec<u8>; 4],
}

impl Descriptors {
    #[must_use]
    pub fn new(identity: &Identity) -> Self {
        let [vendor_low, vendor_high] = identity.vendor.to_le_bytes();
        let [product_low, product_high] = identity.product.to_le_bytes();
        let [release_low, release_high] = identity.release.to_le_bytes();
        Self {
            #[rustfmt::skip]
            device: [
                18, DEVICE,
                0x00, 0x02,             // USB 2.0
                0, 0, 0,                // class, subclass, protocol: the interfaces say
                64,                     // the control endpoint's packet: 64 at high speed
                vendor_low, vendor_high, product_low, product_high,
                release_low, release_high,
                1, 2, 3,                // the strings: manufacturer, name, serial number
                1,                      // configurations
            ],
            configuration: CONFIGURATION_BYTES,
            strings: [
                vec![4, STRING, 0x09, 0x04], // the one language: English (United States)
                string(&identity.manufacturer),
                string(&identity.name),
                string(&identity.serial),
            ],
        }
    }

    /// The descriptor a `GET_DESCRIPTOR` names by the value field of its SETUP packet: the type in
    /// the high byte, the index in the low one. `None` is a stall: the qualifier, the other-speed
    /// configuration and the BOS are among what a device of this kind does not have.
    #[must_use]
    pub fn get(&self, value: u16) -> Option<&[u8]> {
        let [index, kind] = value.to_le_bytes();
        match (kind, index) {
            (DEVICE, 0) => Some(&self.device),
            (CONFIGURATION, 0) => Some(&self.configuration),
            (STRING, index) => self.strings.get(usize::from(index)).map(Vec::as_slice),
            _ => None,
        }
    }
}

/// A string descriptor. Its length is one byte, so what does not fit is left out, whole characters
/// at a time.
fn string(text: &str) -> Vec<u8> {
    let mut bytes = vec![0, STRING];
    for character in text.chars() {
        let mut units = [0; 2];
        let units = character.encode_utf16(&mut units);
        if bytes.len() + units.len() * 2 > usize::from(u8::MAX) {
            break;
        }
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes[0] = u8::try_from(bytes.len()).unwrap_or(u8::MAX);
    bytes
}

#[rustfmt::skip]
const CONFIGURATION_BYTES: [u8; CONFIGURATION_LEN] = {
    let [packet_low, packet_high] = MAX_PACKET.to_le_bytes();
    let [rate_low, rate_middle, rate_high, _] = crate::RATE.to_le_bytes();
    [
        // The configuration: number 1, powered from the bus, 100 mA.
        9, CONFIGURATION, CONFIGURATION_LEN as u8, 0, INTERFACES, 1, 0, 0x80, 50,
        // Interface 0, audio control, named as the device is.
        9, 4, 0, 0, 0, 1, 1, 0, 2,
        // Its header: class 1.0, 30 bytes with the two terminals, streaming on interface 1.
        9, 0x24, 1, 0x00, 0x01, 30, 0, 1, STREAMING_INTERFACE,
        // Terminal 1: a microphone (0x0201), two channels, left and right.
        12, 0x24, 2, 1, 0x01, 0x02, 0, 2, 0x03, 0x00, 0, 0,
        // Terminal 2: to the host (0x0101), from terminal 1.
        9, 0x24, 3, 2, 0x01, 0x01, 0, 1, 0,
        // Interface 1, audio streaming, setting 0: silent, no endpoint and no bandwidth.
        9, 4, STREAMING_INTERFACE, 0, 0, 1, 2, 0, 0,
        // Setting 1: streaming, one endpoint.
        9, 4, STREAMING_INTERFACE, 1, 1, 1, 2, 0, 0,
        // From terminal 2, a frame of delay, PCM.
        7, 0x24, 1, 2, 1, 0x01, 0x00,
        // Type I: two channels of two bytes, 16 bits, one rate.
        11, 0x24, 2, 1, 2, 2, 16, 1, rate_low, rate_middle, rate_high,
        // The endpoint: in, isochronous and asynchronous, every 2^(4-1) microframes: 1 ms.
        9, 5, 0x80 | ENDPOINT, 0x05, packet_low, packet_high, 4, 0, 0,
        // Its class part: no rate and no pitch control.
        7, 0x25, 1, 0, 0, 0, 0,
    ]
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BYTES_PER_FRAME, FRAMES_PER_PACKET};

    fn identity() -> Identity {
        Identity {
            vendor: 0x1234,
            product: 0xABCD,
            release: 0x0130,
            manufacturer: "CrossFX".into(),
            name: "CrossFX Microphone".into(),
            serial: "0123456789AB".into(),
        }
    }

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("hex"))
            .collect()
    }

    /// The bytes of the design, §6.2, written down there on their own.
    #[test]
    fn the_descriptors_are_the_designs() {
        let descriptors = Descriptors::new(&identity());
        assert_eq!(
            descriptors.get(0x0100).expect("device"),
            bytes("12 01 00 02 00 00 00 40 34 12 CD AB 30 01 01 02 03 01")
        );
        assert_eq!(
            descriptors.get(0x0200).expect("configuration"),
            bytes(
                "09 02 64 00 02 01 00 80 32
                 09 04 00 00 00 01 01 00 02
                 09 24 01 00 01 1E 00 01 01
                 0C 24 02 01 01 02 00 02 03 00 00 00
                 09 24 03 02 01 01 00 01 00
                 09 04 01 00 00 01 02 00 00
                 09 04 01 01 01 01 02 00 00
                 07 24 01 02 01 01 00
                 0B 24 02 01 02 02 10 01 80 BB 00
                 09 05 81 05 C4 00 04 00 00
                 07 25 01 00 00 00 00"
            )
        );
        assert_eq!(
            descriptors.get(0x0300).expect("languages"),
            bytes("04 03 09 04")
        );
    }

    /// Every descriptor's length leads to the next one, and the totals are what they enclose.
    #[test]
    fn the_lengths_add_up() {
        let mut at = 0;
        let mut kinds = Vec::new();
        let mut control = 0;
        while at < CONFIGURATION_BYTES.len() {
            let length = usize::from(CONFIGURATION_BYTES[at]);
            assert!(length >= 2);
            let kind = CONFIGURATION_BYTES[at + 1];
            // The class descriptors of the control interface: between interface 0 and the next.
            if kind == 0x24 && kinds.iter().filter(|kind| **kind == 4).count() == 1 {
                control += length;
            }
            kinds.push(kind);
            at += length;
        }
        assert_eq!(at, CONFIGURATION_BYTES.len());
        assert_eq!(
            usize::from(u16::from_le_bytes([
                CONFIGURATION_BYTES[2],
                CONFIGURATION_BYTES[3]
            ])),
            CONFIGURATION_BYTES.len()
        );
        assert_eq!(control, usize::from(CONFIGURATION_BYTES[23]));
        assert_eq!(kinds.iter().filter(|kind| **kind == 5).count(), 1);
    }

    #[test]
    fn a_packet_fits_the_endpoint() {
        assert!(FRAMES_PER_PACKET * BYTES_PER_FRAME <= usize::from(MAX_PACKET));
        assert_eq!(FRAMES_PER_PACKET * 1000, crate::RATE as usize);
    }

    #[test]
    fn strings_are_utf16_and_never_too_long() {
        let descriptors = Descriptors::new(&identity());
        let name = descriptors.get(0x0302).expect("name");
        assert_eq!(usize::from(name[0]), name.len());
        assert_eq!(name[1], 3);
        assert_eq!(&name[2..6], b"C\0r\0");
        assert_eq!(name.len(), 2 + 2 * "CrossFX Microphone".len());

        let long = string(&"я".repeat(300));
        assert_eq!(usize::from(long[0]), long.len());
        assert_eq!(long.len(), 254);
        // A character of two units is kept whole or left out.
        let pairs = string(&"🎤".repeat(100));
        assert_eq!(pairs.len(), 254);
        assert_eq!(string("").len(), 2);
    }

    #[test]
    fn what_the_device_does_not_have_stalls() {
        let descriptors = Descriptors::new(&identity());
        for value in [0x0600, 0x0700, 0x0F00, 0x0101, 0x0201, 0x0304, 0x03EE, 0] {
            assert_eq!(descriptors.get(value), None, "{value:#06x}");
        }
    }
}
