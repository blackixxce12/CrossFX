//! USB/IP 1.1.1 as the server speaks it: the handshake and the transfer packets, parsed from and
//! built into byte slices. No input or output here, and no trust in the peer: every length is
//! checked against a bound before it becomes the size of anything.
//!
//! All fields are big-endian, except the eight bytes of a SETUP packet, which travel as they are
//! (little-endian inside). The authority is what usbip-win2 0.9.8.1 checks in what it receives
//! (`drivers/ude/wsk_receive.cpp`, `drivers/libdrv/pdu.cpp`): an answer it finds wrong costs the
//! device its connection.

/// The protocol's version, 1.1.1, in every handshake packet.
pub const VERSION: u16 = 0x0111;
/// Bytes of a handshake packet's header.
pub const OP_HEADER: usize = 8;
/// Bytes of a bus id, in a request and in an answer.
pub const BUS_ID: usize = 32;
/// Bytes of a transfer packet's header, whichever of the four it is.
pub const HEADER: usize = 48;
/// Bytes of one isochronous packet's descriptor.
pub const ISO_DESCRIPTOR: usize = 16;
/// Bytes describing a device in an answer to an import.
pub const DEVICE_RECORD: usize = 312;

/// The most packets one isochronous transfer may have: the driver's own limit.
pub const MAX_ISO_PACKETS: usize = 1024;
/// The longest buffer a control transfer may name.
pub const MAX_TRANSFER: usize = 64 * 1024;
/// The longest buffer an isochronous transfer may name: [`MAX_ISO_PACKETS`] packets of the
/// endpoint's 196 bytes come to 200 704, so the control transfers' limit would refuse a transfer
/// the driver allows.
pub const MAX_ISO_TRANSFER: usize = 256 * 1024;

const OP_REQ_IMPORT: u16 = 0x8003;
const OP_REP_IMPORT: u16 = 0x0003;
const OP_REQ_DEVLIST: u16 = 0x8005;
const OP_REP_DEVLIST: u16 = 0x0005;

const CMD_SUBMIT: u32 = 1;
const CMD_UNLINK: u32 = 2;
const RET_SUBMIT: u32 = 3;
const RET_UNLINK: u32 = 4;

/// `-EPIPE`: the endpoint stalled, which is how a device refuses a request.
pub const STATUS_STALL: i32 = -32;
/// `-ECONNRESET`: the transfer was cancelled before it completed.
pub const STATUS_UNLINKED: i32 = -104;

/// What a peer sent that no USB/IP client sends. The connection is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProtoError {
    #[error("USB/IP version {0:#06x}, not 1.1.1")]
    Version(u16),
    #[error("unknown handshake request {0:#06x}")]
    Operation(u16),
    #[error("unknown command {0}")]
    Command(u32),
    #[error("transfer direction {0}")]
    Direction(u32),
    #[error("endpoint {0}")]
    Endpoint(u32),
    #[error("transfer length {0}")]
    Length(i32),
    #[error("{0} isochronous packets")]
    Packets(i32),
    #[error("isochronous packet {0} lies outside its buffer")]
    IsoPacket(usize),
    #[error("the packet is cut short")]
    Truncated,
}

/// A handshake request, from its header; an import is followed by [`BUS_ID`] bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Import,
    DeviceList,
}

impl Operation {
    /// Bytes that follow the header.
    #[must_use]
    pub const fn body(self) -> usize {
        match self {
            Self::Import => BUS_ID,
            Self::DeviceList => 0,
        }
    }

    /// # Errors
    /// For another version and for a request the server does not know.
    pub fn parse(header: &[u8; OP_HEADER]) -> Result<Self, ProtoError> {
        let version = u16::from_be_bytes([header[0], header[1]]);
        if version != VERSION {
            return Err(ProtoError::Version(version));
        }
        match u16::from_be_bytes([header[2], header[3]]) {
            OP_REQ_IMPORT => Ok(Self::Import),
            OP_REQ_DEVLIST => Ok(Self::DeviceList),
            other => Err(ProtoError::Operation(other)),
        }
    }
}

/// The status of an answer to an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStatus {
    Ok = 0,
    Busy = 2,
    NoDevice = 4,
}

/// The device as an answer to an import describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceRecord {
    pub vendor: u16,
    pub product: u16,
    pub release: u16,
    pub interfaces: u8,
}

/// The one bus id the server exports.
pub const EXPORTED_BUS_ID: &str = "1-1";
/// `sysfs` paths are what a Linux server sends here; the driver only traces it.
const EXPORTED_PATH: &str = "/crossfx/usb1/1-1";
/// `USB_SPEED_HIGH`: the driver leaves a high-speed device's descriptors as they are, and patches
/// a full-speed one's.
const SPEED_HIGH: u32 = 3;

/// Whether a request's bus id, padded with zeros, names the exported device.
#[must_use]
pub fn is_exported(bus_id: &[u8; BUS_ID]) -> bool {
    let name = EXPORTED_BUS_ID.as_bytes();
    bus_id.starts_with(name) && bus_id[name.len()] == 0
}

fn op_header(out: &mut Vec<u8>, code: u16, status: u32) {
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
}

fn padded(out: &mut Vec<u8>, text: &str, size: usize) {
    let end = out.len() + size;
    out.extend(text.bytes().take(size - 1));
    out.resize(end, 0);
}

/// The answer to an import that is granted. The bus id has to be the one asked for, or the driver
/// calls it a protocol error.
pub fn import_granted(out: &mut Vec<u8>, device: &DeviceRecord) {
    op_header(out, OP_REP_IMPORT, ImportStatus::Ok as u32);
    padded(out, EXPORTED_PATH, 256);
    padded(out, EXPORTED_BUS_ID, BUS_ID);
    for number in [1_u32, 1, SPEED_HIGH] {
        out.extend_from_slice(&number.to_be_bytes());
    }
    for number in [device.vendor, device.product, device.release] {
        out.extend_from_slice(&number.to_be_bytes());
    }
    // Class, subclass and protocol are the interfaces' to say; configuration 1 of 1.
    out.extend_from_slice(&[0, 0, 0, 1, 1, device.interfaces]);
}

/// The answer to an import that is refused: the header alone.
pub fn import_refused(out: &mut Vec<u8>, status: ImportStatus) {
    op_header(out, OP_REP_IMPORT, status as u32);
}

/// The answer to a request for the device list: none. An attach does not ask for it, and whoever
/// else connects need not learn what is here.
pub fn empty_device_list(out: &mut Vec<u8>) {
    op_header(out, OP_REP_DEVLIST, 0);
    out.extend_from_slice(&0_u32.to_be_bytes());
}

/// A SETUP packet, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl Setup {
    #[must_use]
    pub const fn parse(bytes: [u8; 8]) -> Self {
        Self {
            request_type: bytes[0],
            request: bytes[1],
            value: u16::from_le_bytes([bytes[2], bytes[3]]),
            index: u16::from_le_bytes([bytes[4], bytes[5]]),
            length: u16::from_le_bytes([bytes[6], bytes[7]]),
        }
    }
}

/// A transfer the host asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Submit {
    pub seqnum: u32,
    /// To the host.
    pub inbound: bool,
    pub endpoint: u8,
    /// The transfer buffer's length, in bytes.
    pub length: usize,
    pub start_frame: i32,
    /// The isochronous packets, or `None` for any other transfer.
    pub packets: Option<usize>,
    pub setup: Setup,
}

impl Submit {
    /// Bytes of data that follow the header: an outbound transfer's buffer.
    #[must_use]
    pub const fn data_len(&self) -> usize {
        if self.inbound { 0 } else { self.length }
    }

    /// Bytes of isochronous descriptors that follow the data.
    #[must_use]
    pub const fn descriptors_len(&self) -> usize {
        match self.packets {
            Some(packets) => packets * ISO_DESCRIPTOR,
            None => 0,
        }
    }
}

/// A packet from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Submit(Submit),
    /// Cancel the transfer `victim`.
    Unlink {
        seqnum: u32,
        victim: u32,
    },
}

fn be_u32(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_be_bytes(word)
}

fn be_i32(bytes: &[u8], at: usize) -> i32 {
    be_u32(bytes, at).cast_signed()
}

impl Command {
    /// # Errors
    /// For a command, a direction, an endpoint, a length or a packet count no client sends. The
    /// transfer flags are not looked at: `URB_SHORT_NOT_OK` is set on every control transfer, and a
    /// short answer to one is normal all the same.
    pub fn parse(header: &[u8; HEADER]) -> Result<Self, ProtoError> {
        let seqnum = be_u32(header, 4);
        match be_u32(header, 0) {
            CMD_SUBMIT => {}
            CMD_UNLINK => {
                return Ok(Self::Unlink {
                    seqnum,
                    victim: be_u32(header, 20),
                });
            }
            other => return Err(ProtoError::Command(other)),
        }
        let inbound = match be_u32(header, 12) {
            0 => false,
            1 => true,
            other => return Err(ProtoError::Direction(other)),
        };
        let endpoint = be_u32(header, 16);
        let endpoint = u8::try_from(endpoint)
            .ok()
            .filter(|number| *number < 16)
            .ok_or(ProtoError::Endpoint(endpoint))?;
        let packets = match be_i32(header, 32) {
            // Not isochronous: -1 as the protocol has it, 0 as older clients send it.
            -1 | 0 => None,
            count => Some(
                usize::try_from(count)
                    .ok()
                    .filter(|count| *count <= MAX_ISO_PACKETS)
                    .ok_or(ProtoError::Packets(count))?,
            ),
        };
        let length = be_i32(header, 24);
        let limit = if packets.is_some() {
            MAX_ISO_TRANSFER
        } else {
            MAX_TRANSFER
        };
        let length = usize::try_from(length)
            .ok()
            .filter(|length| *length <= limit)
            .ok_or(ProtoError::Length(length))?;
        let mut setup = [0; 8];
        setup.copy_from_slice(&header[40..48]);
        Ok(Self::Submit(Submit {
            seqnum,
            inbound,
            endpoint,
            length,
            start_frame: be_i32(header, 28),
            packets,
            setup: Setup::parse(setup),
        }))
    }
}

/// One packet of an isochronous transfer: its place in the transfer buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoPacket {
    pub offset: u32,
    pub length: u32,
}

/// Read a transfer's isochronous descriptors into `packets`, which is cleared first and keeps its
/// allocation from one transfer to the next.
///
/// # Errors
/// For bytes that are no whole number of descriptors, and for a packet outside the buffer.
pub fn parse_iso(
    bytes: &[u8],
    buffer: usize,
    packets: &mut Vec<IsoPacket>,
) -> Result<(), ProtoError> {
    packets.clear();
    if !bytes.len().is_multiple_of(ISO_DESCRIPTOR) {
        return Err(ProtoError::Truncated);
    }
    for (index, descriptor) in bytes.as_chunks::<ISO_DESCRIPTOR>().0.iter().enumerate() {
        let packet = IsoPacket {
            offset: be_u32(descriptor, 0),
            length: be_u32(descriptor, 4),
        };
        if u64::from(packet.offset) + u64::from(packet.length) > buffer as u64 {
            return Err(ProtoError::IsoPacket(index));
        }
        packets.push(packet);
    }
    Ok(())
}

/// A header of an answer: `devid`, the direction and the endpoint are zero in all of them.
fn ret_header(out: &mut Vec<u8>, command: u32, seqnum: u32, body: [i32; 5]) {
    out.extend_from_slice(&command.to_be_bytes());
    out.extend_from_slice(&seqnum.to_be_bytes());
    out.extend_from_slice(&[0; 12]);
    for field in body {
        out.extend_from_slice(&field.to_be_bytes());
    }
    out.extend_from_slice(&[0; 8]);
}

fn wire(length: usize) -> i32 {
    // Never past the bounds above, which are far below the limit.
    i32::try_from(length).unwrap_or(i32::MAX)
}

/// The answer to a transfer that is not isochronous. `length` is what was transferred: `data`'s
/// length to the host, what was taken from it otherwise, with `data` empty.
pub fn ret_submit(out: &mut Vec<u8>, seqnum: u32, status: i32, length: usize, data: &[u8]) {
    ret_header(out, RET_SUBMIT, seqnum, [status, wire(length), 0, 0, 0]);
    out.extend_from_slice(data);
}

/// The header of the answer to an isochronous transfer. The data follows without the gaps between
/// the packets, `length` bytes in all, then one [`ret_iso_descriptor`] per packet.
pub fn ret_iso_header(
    out: &mut Vec<u8>,
    seqnum: u32,
    status: i32,
    length: usize,
    start_frame: i32,
    packets: usize,
) {
    let errors = if status == 0 { 0 } else { wire(packets) };
    ret_header(
        out,
        RET_SUBMIT,
        seqnum,
        [status, wire(length), start_frame, wire(packets), errors],
    );
}

/// One packet of an isochronous answer: its place in the host's buffer, as the request gave it,
/// and how much of it was filled.
pub fn ret_iso_descriptor(out: &mut Vec<u8>, packet: IsoPacket, actual: u32, status: i32) {
    for field in [packet.offset, packet.length, actual, status.cast_unsigned()] {
        out.extend_from_slice(&field.to_be_bytes());
    }
}

/// The answer to a cancellation: [`STATUS_UNLINKED`] for a transfer that had not been answered and
/// now never will be, 0 for one whose answer went out first.
pub fn ret_unlink(out: &mut Vec<u8>, seqnum: u32, status: i32) {
    ret_header(out, RET_UNLINK, seqnum, [status, 0, 0, 0, 0]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header as the driver builds one: nine words after the command, then the SETUP bytes.
    fn header(words: [i32; 10], setup: [u8; 8]) -> [u8; HEADER] {
        let mut bytes = [0; HEADER];
        for (at, word) in words.iter().enumerate() {
            bytes[at * 4..at * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        bytes[40..].copy_from_slice(&setup);
        bytes
    }

    #[test]
    fn an_import_request_is_read_and_another_version_refused() {
        assert_eq!(
            Operation::parse(&[1, 0x11, 0x80, 3, 0, 0, 0, 0]),
            Ok(Operation::Import)
        );
        assert_eq!(
            Operation::parse(&[1, 0x11, 0x80, 5, 0, 0, 0, 0]),
            Ok(Operation::DeviceList)
        );
        assert_eq!(
            Operation::parse(&[1, 0x06, 0x80, 3, 0, 0, 0, 0]),
            Err(ProtoError::Version(0x0106))
        );
        assert_eq!(
            Operation::parse(b"GET / HT"),
            Err(ProtoError::Version(0x4745))
        );
        assert_eq!(
            Operation::parse(&[1, 0x11, 0, 3, 0, 0, 0, 0]),
            Err(ProtoError::Operation(3))
        );
    }

    #[test]
    fn a_bus_id_matches_whole() {
        let id = |text: &str| {
            let mut bytes = [0; BUS_ID];
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            bytes
        };
        assert!(is_exported(&id("1-1")));
        assert!(!is_exported(&id("1-1.2")));
        assert!(!is_exported(&id("1-")));
        assert!(!is_exported(&id("")));
        assert!(!is_exported(&[b'1'; BUS_ID]));
    }

    #[test]
    fn the_import_answer_has_the_protocols_layout() {
        let mut out = Vec::new();
        import_granted(
            &mut out,
            &DeviceRecord {
                vendor: 0x1209,
                product: 0x0001,
                release: 0x0130,
                interfaces: 2,
            },
        );
        assert_eq!(out.len(), OP_HEADER + DEVICE_RECORD);
        assert_eq!(&out[..8], &[1, 0x11, 0, 3, 0, 0, 0, 0]);
        assert_eq!(&out[8..26], b"/crossfx/usb1/1-1\0");
        assert_eq!(&out[264..268], b"1-1\0");
        assert!(out[268..296].iter().all(|byte| *byte == 0));
        assert_eq!(
            &out[296..],
            &[
                0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0x12, 0x09, 0, 1, 1, 0x30, 0, 0, 0, 1, 1, 2
            ]
        );
        out.clear();
        import_refused(&mut out, ImportStatus::NoDevice);
        assert_eq!(out, [1, 0x11, 0, 3, 0, 0, 0, 4]);
        out.clear();
        empty_device_list(&mut out);
        assert_eq!(out, [1, 0x11, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_control_request_is_read() {
        let bytes = header(
            [1, 7, 0x1_0001, 1, 0, 0x200, 18, 0, -1, 0],
            [0x80, 6, 0, 1, 0, 0, 18, 0],
        );
        let Ok(Command::Submit(submit)) = Command::parse(&bytes) else {
            panic!("not a submit");
        };
        assert_eq!(submit.seqnum, 7);
        assert!(submit.inbound);
        assert_eq!(
            (submit.endpoint, submit.length, submit.packets),
            (0, 18, None)
        );
        assert_eq!((submit.data_len(), submit.descriptors_len()), (0, 0));
        assert_eq!(
            submit.setup,
            Setup {
                request_type: 0x80,
                request: 6,
                value: 0x0100,
                index: 0,
                length: 18
            }
        );
    }

    #[test]
    fn the_payload_follows_the_direction() {
        let read = |direction, packets| {
            let bytes = header([1, 7, 0, direction, 1, 0, 1960, 5, packets, 4], [0; 8]);
            match Command::parse(&bytes) {
                Ok(Command::Submit(submit)) => (submit.data_len(), submit.descriptors_len()),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(read(1, 10), (0, 160));
        assert_eq!(read(0, 10), (1960, 160));
        assert_eq!(read(0, -1), (1960, 0));
        assert_eq!(read(1, 0), (0, 0));
    }

    #[test]
    fn hostile_headers_are_refused() {
        let submit = |at: usize, value: i32| {
            let mut words = [1, 7, 0, 1, 1, 0, 1960, 0, 10, 4];
            words[at] = value;
            Command::parse(&header(words, [0; 8])).map(|_| ())
        };
        assert_eq!(submit(1, 7), Ok(()));
        assert_eq!(submit(0, 0), Err(ProtoError::Command(0)));
        assert_eq!(submit(0, 3), Err(ProtoError::Command(3)));
        assert_eq!(submit(3, 2), Err(ProtoError::Direction(2)));
        assert_eq!(submit(4, 16), Err(ProtoError::Endpoint(16)));
        assert_eq!(submit(4, -1), Err(ProtoError::Endpoint(u32::MAX)));
        assert_eq!(submit(6, -1), Err(ProtoError::Length(-1)));
        assert_eq!(submit(6, i32::MAX), Err(ProtoError::Length(i32::MAX)));
        assert_eq!(submit(8, 1024), Ok(()));
        assert_eq!(submit(8, 1025), Err(ProtoError::Packets(1025)));
        assert_eq!(submit(8, -2), Err(ProtoError::Packets(-2)));
        // A control transfer's bound is the smaller one.
        let mut words = [1, 7, 0, 0, 0, 0, 0x1_0001, 0, -1, 0];
        assert!(Command::parse(&header(words, [0; 8])).is_err());
        words[6] = 0x1_0000;
        assert!(Command::parse(&header(words, [0; 8])).is_ok());
    }

    /// Whatever 48 bytes arrive, parsing answers and what it accepts is within the bounds.
    #[test]
    fn random_headers_never_panic_and_stay_within_the_bounds() {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut accepted = 0;
        for round in 0..200_000 {
            let mut bytes = [0; HEADER];
            for byte in &mut bytes {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *byte = state.to_be_bytes()[0];
            }
            // Mostly plausible fields, or nothing would get past the first check.
            if round % 8 != 0 {
                bytes[..4].copy_from_slice(&1_u32.to_be_bytes());
                bytes[12..15].fill(0);
                bytes[15] &= 1;
                bytes[16..19].fill(0);
                bytes[19] &= 15;
                bytes[24..26].fill(0);
                bytes[32..34].fill(0);
            }
            if let Ok(Command::Submit(submit)) = Command::parse(&bytes) {
                accepted += 1;
                assert!(submit.data_len() <= MAX_ISO_TRANSFER);
                assert!(submit.descriptors_len() <= MAX_ISO_PACKETS * ISO_DESCRIPTOR);
                assert!(submit.endpoint < 16);
            }
        }
        assert!(accepted > 100);
    }

    #[test]
    fn iso_descriptors_stay_inside_the_buffer() {
        let descriptor = |offset: u32, length: u32| {
            let mut bytes = Vec::new();
            ret_iso_descriptor(&mut bytes, IsoPacket { offset, length }, 0, 0);
            bytes
        };
        let mut packets = vec![IsoPacket {
            offset: 9,
            length: 9,
        }];
        let mut bytes = descriptor(0, 196);
        bytes.extend(descriptor(196, 196));
        assert_eq!(parse_iso(&bytes, 392, &mut packets), Ok(()));
        assert_eq!(packets.len(), 2);
        assert_eq!(
            packets[1],
            IsoPacket {
                offset: 196,
                length: 196
            }
        );
        assert_eq!(
            parse_iso(&bytes, 391, &mut packets),
            Err(ProtoError::IsoPacket(1))
        );
        assert_eq!(
            parse_iso(&bytes[..31], 392, &mut packets),
            Err(ProtoError::Truncated)
        );
        assert_eq!(
            parse_iso(&descriptor(u32::MAX, u32::MAX), 392, &mut packets),
            Err(ProtoError::IsoPacket(0))
        );
    }

    #[test]
    fn answers_have_the_protocols_layout() {
        let mut out = Vec::new();
        ret_submit(&mut out, 9, 0, 2, &[0xAA, 0xBB]);
        assert_eq!(out.len(), HEADER + 2);
        assert_eq!(&out[..8], &[0, 0, 0, 3, 0, 0, 0, 9]);
        assert!(out[8..24].iter().all(|byte| *byte == 0));
        assert_eq!(&out[24..28], &[0, 0, 0, 2]);
        assert!(out[28..48].iter().all(|byte| *byte == 0));

        out.clear();
        ret_iso_header(&mut out, 5, 0, 1920, 77, 10);
        assert_eq!(out.len(), HEADER);
        assert_eq!(&out[24..28], &1920_i32.to_be_bytes());
        assert_eq!(&out[28..32], &77_i32.to_be_bytes());
        assert_eq!(&out[32..36], &10_i32.to_be_bytes());
        assert_eq!(&out[36..40], &[0; 4]);

        out.clear();
        ret_unlink(&mut out, 6, STATUS_UNLINKED);
        assert_eq!(out.len(), HEADER);
        assert_eq!(&out[..8], &[0, 0, 0, 4, 0, 0, 0, 6]);
        assert_eq!(&out[20..24], &(-104_i32).to_be_bytes());
    }
}
