//! usbip-win2's virtual host controller: the structures its IOCTLs take, and on Windows the calls.
//!
//! The structures are those of release 0.9.8.1 (`include/usbip/vhci.h` at the tag `v.0.9.8.1`),
//! and the driver takes no others: it compares every size. The development branch has already
//! changed them, so the calls are made to a driver of exactly the known version and to no other
//! ([`SUPPORTED_VERSION`]).
//!
//! Any program may make these calls, elevated or not: the driver lets everyone in.
//!
//! # What is never sent
//!
//! * An unplug of a port that is not positive: it unplugs every device of every program.
//!   [`Port`] cannot hold one.
//! * A cancellation of attach attempts without a location: it cancels everyone's.
//! * An attach with `wsk_events` off: that way of receiving crashes Windows in this release (its
//!   issue 209).
//! * The attach that tries again by itself, and the list of devices to attach at start-up: a
//!   microphone without CrossFX behind it must not come back on its own.

use std::mem::offset_of;
use std::num::NonZeroI32;

use crate::proto::{BUS_ID, EXPORTED_BUS_ID};

/// The one release whose structures these are.
pub const SUPPORTED_VERSION: &str = "0.9.8.1";

const HOST: &str = "127.0.0.1";
const SERVICE_LEN: usize = 32;
const HOST_LEN: usize = 1025;
const SERIAL_LEN: usize = 16;

/// `CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + function, METHOD_BUFFERED, FILE_READ_DATA |
/// FILE_WRITE_DATA)`.
const fn ioctl(function: u32) -> u32 {
    0x22 << 16 | 3 << 14 | (0x800 + function) << 2
}

/// Unplug a device: [`PlugOut`].
pub const PLUGOUT_HARDWARE: u32 = ioctl(1);
/// List the imported devices: [`ImportedList`].
pub const GET_IMPORTED_DEVICES: u32 = ioctl(2);
/// Cancel the attempts at a location: [`StopAttempts`].
pub const STOP_ATTACH_ATTEMPTS: u32 = ioctl(5);
/// Attach, in one attempt: [`PlugIn`].
pub const PLUGIN_HARDWARE_ONCE: u32 = ioctl(6);

const _: () = assert!(PLUGOUT_HARDWARE == 0x0022_E004);
const _: () = assert!(GET_IMPORTED_DEVICES == 0x0022_E008);
const _: () = assert!(STOP_ATTACH_ATTEMPTS == 0x0022_E014);
const _: () = assert!(PLUGIN_HARDWARE_ONCE == 0x0022_E018);

/// `usbip::vhci::imported_device_location`, the base class of the others. The gaps at the ends of
/// these are the compiler's padding, written out so that no byte handed to the kernel is left to
/// chance.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RawLocation {
    port: i32,
    hash: u32,
    bus_id: [u8; BUS_ID],
    service: [u8; SERVICE_LEN],
    host: [u8; HOST_LEN],
    gap: [u8; 3],
}

const _: () = assert!(size_of::<RawLocation>() == 1100);
const _: () = assert!(offset_of!(RawLocation, port) == 0);
const _: () = assert!(offset_of!(RawLocation, hash) == 4);
const _: () = assert!(offset_of!(RawLocation, bus_id) == 8);
const _: () = assert!(offset_of!(RawLocation, service) == 40);
const _: () = assert!(offset_of!(RawLocation, host) == 72);

/// `usbip::vhci::ioctl::plugin_hardware`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PlugIn {
    size: u32,
    location: RawLocation,
    serial: [u8; SERIAL_LEN],
    wsk_events: u8,
    gap: [u8; 3],
}

const _: () = assert!(size_of::<PlugIn>() == 1124);
const _: () = assert!(offset_of!(PlugIn, location) == 4);
const _: () = assert!(offset_of!(PlugIn, serial) == 1104);
const _: () = assert!(offset_of!(PlugIn, wsk_events) == 1120);

/// How much of [`PlugIn`] comes back: the size and the port.
pub const PLUG_IN_ANSWER: usize = 8;

/// `usbip::vhci::ioctl::plugout_hardware`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlugOut {
    size: u32,
    port: i32,
}

const _: () = assert!(size_of::<PlugOut>() == 8);
const _: () = assert!(offset_of!(PlugOut, port) == 4);

/// `usbip::vhci::ioctl::stop_attach_attempts`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StopAttempts {
    size: u32,
    location: RawLocation,
    count: i32,
}

const _: () = assert!(size_of::<StopAttempts>() == 1108);
const _: () = assert!(offset_of!(StopAttempts, count) == 1104);

/// `usbip::vhci::imported_device`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RawImported {
    location: RawLocation,
    devid: u32,
    speed: u32,
    vendor: u16,
    product: u16,
    serial: [u8; SERIAL_LEN],
    serial_index: u8,
    wsk_events: u8,
    gap: [u8; 2],
}

const _: () = assert!(size_of::<RawImported>() == 1132);
const _: () = assert!(offset_of!(RawImported, devid) == 1100);
const _: () = assert!(offset_of!(RawImported, vendor) == 1108);
const _: () = assert!(offset_of!(RawImported, product) == 1110);
const _: () = assert!(offset_of!(RawImported, serial) == 1112);
const _: () = assert!(offset_of!(RawImported, serial_index) == 1128);
const _: () = assert!(offset_of!(RawImported, wsk_events) == 1129);

/// More than the controller has ports: 30 for USB 2 and 30 for USB 3.
const LIST_ROOM: usize = 64;

/// `usbip::vhci::ioctl::get_imported_devices`, with room for every port there is. In C++ the array
/// has one element, and `size` is that structure's, whatever the room.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ImportedList {
    size: u32,
    devices: [RawImported; LIST_ROOM],
}

const LIST_HEADER: usize = offset_of!(ImportedList, devices);
const LIST_SIZE: usize = LIST_HEADER + size_of::<RawImported>();
const _: () = assert!(LIST_HEADER == 4);
const _: () = assert!(LIST_SIZE == 1136);

/// A structure's size as its first field has it.
const fn declared(size: usize) -> u32 {
    assert!(size < 1 << 16);
    // Checked on the line above.
    #[allow(clippy::cast_possible_truncation)]
    let size = size as u32;
    size
}

/// Text in a field, padded with zeros. The fields are far longer than what this module puts there.
fn field<const N: usize>(text: &str) -> [u8; N] {
    let mut bytes = [0; N];
    for (byte, letter) in bytes[..N - 1].iter_mut().zip(text.bytes()) {
        *byte = letter;
    }
    bytes
}

/// The text of a field: up to the first zero.
fn text(field: &[u8]) -> String {
    let end = field.iter().position(|byte| *byte == 0);
    String::from_utf8_lossy(&field[..end.unwrap_or(field.len())]).into_owned()
}

/// Where a device is imported from: our server, by its port on 127.0.0.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub service: u16,
}

impl Location {
    fn raw(self) -> RawLocation {
        RawLocation {
            port: 0,
            hash: 0,
            bus_id: field(EXPORTED_BUS_ID),
            service: field(&self.service.to_string()),
            host: field(HOST),
            gap: [0; 3],
        }
    }
}

/// A port of the virtual hub with a device on it: always positive (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port(NonZeroI32);

impl Port {
    #[must_use]
    pub fn new(number: i32) -> Option<Self> {
        NonZeroI32::new(number)
            .filter(|number| number.is_positive())
            .map(Self)
    }

    #[must_use]
    pub const fn number(self) -> i32 {
        self.0.get()
    }
}

impl PlugIn {
    #[must_use]
    pub fn new(location: Location) -> Self {
        Self {
            size: declared(size_of::<Self>()),
            location: location.raw(),
            // The device has a serial number of its own; the driver's way of giving it one does
            // not work in this release.
            serial: [0; SERIAL_LEN],
            wsk_events: 1,
            gap: [0; 3],
        }
    }

    /// The port the driver put the device on.
    #[must_use]
    pub fn port(&self) -> Option<Port> {
        Port::new(self.location.port)
    }
}

impl PlugOut {
    #[must_use]
    pub fn new(port: Port) -> Self {
        Self {
            size: declared(size_of::<Self>()),
            port: port.number(),
        }
    }
}

impl StopAttempts {
    #[must_use]
    pub fn new(location: Location) -> Self {
        Self {
            size: declared(size_of::<Self>()),
            location: location.raw(),
            count: 0,
        }
    }

    /// How many attempts were cancelled.
    #[must_use]
    pub const fn count(&self) -> i32 {
        self.count
    }
}

impl ImportedList {
    /// An empty list with the size the driver looks for, on the heap: it is 72 KB long.
    #[must_use]
    pub fn boxed() -> Box<Self> {
        const NONE: RawImported = RawImported {
            location: RawLocation {
                port: 0,
                hash: 0,
                bus_id: [0; BUS_ID],
                service: [0; SERVICE_LEN],
                host: [0; HOST_LEN],
                gap: [0; 3],
            },
            devid: 0,
            speed: 0,
            vendor: 0,
            product: 0,
            serial: [0; SERIAL_LEN],
            serial_index: 0,
            wsk_events: 0,
            gap: [0; 2],
        };
        Box::new(Self {
            size: declared(LIST_SIZE),
            devices: [NONE; LIST_ROOM],
        })
    }

    /// The devices in the first `written` bytes. `None` when that is no whole number of them.
    #[must_use]
    pub fn devices(&self, written: usize) -> Option<Vec<Imported>> {
        let bytes = written.checked_sub(LIST_HEADER)?;
        if !bytes.is_multiple_of(size_of::<RawImported>()) {
            return None;
        }
        let devices = self.devices.get(..bytes / size_of::<RawImported>())?;
        Some(devices.iter().filter_map(Imported::read).collect())
    }
}

/// A device the controller has imported, whoever's it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub port: Port,
    pub host: String,
    pub service: String,
    pub bus_id: String,
    pub vendor: u16,
    pub product: u16,
}

impl Imported {
    fn read(raw: &RawImported) -> Option<Self> {
        Some(Self {
            port: Port::new(raw.location.port)?,
            host: text(&raw.location.host),
            service: text(&raw.location.service),
            bus_id: text(&raw.location.bus_id),
            vendor: raw.vendor,
            product: raw.product,
        })
    }

    /// Where it is imported from, if that is a server like ours: any other host or bus id is
    /// another program's.
    #[must_use]
    pub fn location(&self) -> Option<Location> {
        let ours = self.host == HOST && self.bus_id == EXPORTED_BUS_ID;
        let service = self.service.parse().ok().filter(|_| ours)?;
        Some(Location { service })
    }
}

/// What there is of usbip-win2 on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Driver {
    /// Not installed.
    Missing,
    /// Installed, by its uninstall entry, but its controller is not there: Windows has not been
    /// restarted since, or the device is disabled.
    NotRunning { version: String },
    /// Running in a version whose structures are not known here; without an uninstall entry the
    /// version is empty.
    Unsupported { version: String },
    /// Running, in the supported version.
    Ready,
}

impl Driver {
    /// From the version in the uninstall entry, and whether the controller's interface is there.
    #[must_use]
    pub fn of(version: Option<String>, running: bool) -> Self {
        match (version, running) {
            (None, false) => Self::Missing,
            (Some(version), true) if version == SUPPORTED_VERSION => Self::Ready,
            (version, true) => Self::Unsupported {
                version: version.unwrap_or_default(),
            },
            (Some(version), false) if version == SUPPORTED_VERSION => Self::NotRunning { version },
            // A restart would not help this one.
            (Some(version), false) => Self::Unsupported { version },
        }
    }
}

impl std::fmt::Display for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "driver not found: usbip-win2 is not installed"),
            Self::NotRunning { version } => write!(
                f,
                "driver not running: usbip-win2 {version} is installed, but its host controller \
                 is not there; restart Windows to finish installing it"
            ),
            Self::Unsupported { version } => {
                let version = if version.is_empty() {
                    "of an unknown version"
                } else {
                    version
                };
                write!(
                    f,
                    "driver not supported: usbip-win2 {version} is installed, and only \
                     {SUPPORTED_VERSION} is known"
                )
            }
            Self::Ready => write!(f, "usbip-win2 {SUPPORTED_VERSION} is running"),
        }
    }
}

/// Why the driver refused an attach, as far as it matters to what can be done about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Every port of the virtual hub is taken.
    PortsFull,
    /// The driver speaks another version of the structures or of the protocol.
    Incompatible,
    Other,
}

impl Refusal {
    /// From the error of the call. The driver's own codes are of facility 0x100, numbered in the
    /// order of `userspace/resources/messages.mc`; they come through `GetLastError` unchanged, as
    /// `0xE1000004` for full ports.
    #[must_use]
    pub const fn of(code: u32) -> Self {
        if code >> 30 != 3 || code >> 16 & 0xFFF != 0x100 {
            return Self::Other;
        }
        match code & 0xFFFF {
            2 | 5 => Self::Incompatible,
            4 => Self::PortsFull,
            _ => Self::Other,
        }
    }
}

#[cfg(windows)]
pub use calls::{Controller, driver};

/// The calls themselves.
#[cfg(windows)]
#[allow(unsafe_code)]
mod calls {
    use super::{
        Driver, GET_IMPORTED_DEVICES, Imported, ImportedList, Location, PLUG_IN_ANSWER,
        PLUGIN_HARDWARE_ONCE, PLUGOUT_HARDWARE, PlugIn, PlugOut, Port, STOP_ATTACH_ATTEMPTS,
        StopAttempts,
    };
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
        CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
    };
    use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    use windows_core::{GUID, PCWSTR, w};

    /// `GUID_DEVINTERFACE_USBIP_VHCI`.
    static INTERFACE: GUID = GUID::from_u128(0xB403_0C06_DC5F_4FCC_87EB_E551_5A09_35C0);

    /// The installer's uninstall entry, in the 64-bit view.
    const UNINSTALL: PCWSTR = w!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{199505b0-b93d-4521-a8c7-897818e0205a}_is1"
    );

    /// The version in the uninstall entry.
    fn installed_version() -> Option<String> {
        let mut text = [0_u16; 64];
        let mut size = u32::try_from(size_of_val(&text)).ok()?;
        // SAFETY: the names are static strings; the buffer is as long as `size` says, and both
        // outlive the call.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                UNINSTALL,
                w!("DisplayVersion"),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        if result != ERROR_SUCCESS {
            return None;
        }
        let end = text.iter().position(|unit| *unit == 0)?;
        Some(String::from_utf16_lossy(&text[..end]).trim().to_owned())
    }

    /// The paths of every virtual host controller that is there: one, or none.
    fn interfaces() -> io::Result<Vec<OsString>> {
        let failed = |what: &str, code: u32| io::Error::other(format!("{what}: error {code}"));
        loop {
            let mut length = 0;
            // SAFETY: the GUID is a constant and the out-pointer a local; no device ID.
            let result = unsafe {
                CM_Get_Device_Interface_List_SizeW(
                    &raw mut length,
                    &raw const INTERFACE,
                    None,
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            if result != CR_SUCCESS {
                return Err(failed("CM_Get_Device_Interface_List_Size", result.0));
            }
            let mut list = vec![0_u16; length as usize];
            // SAFETY: as above; the slice carries its own length.
            let result = unsafe {
                CM_Get_Device_Interface_ListW(
                    &raw const INTERFACE,
                    None,
                    &mut list,
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            if result == CR_BUFFER_SMALL {
                // One arrived in between.
                continue;
            }
            if result != CR_SUCCESS {
                return Err(failed("CM_Get_Device_Interface_List", result.0));
            }
            return Ok(list
                .split(|unit| *unit == 0)
                .filter(|path| !path.is_empty())
                .map(OsString::from_wide)
                .collect());
        }
    }

    /// What there is of usbip-win2 on this machine. Reads the registry and the device list.
    ///
    /// # Errors
    /// When Windows will not say.
    pub fn driver() -> io::Result<Driver> {
        Ok(Driver::of(installed_version(), !interfaces()?.is_empty()))
    }

    /// The virtual host controller, open.
    ///
    /// One call at a time goes through one of these, and an attach takes as long as the server
    /// takes to answer: whoever needs another call meanwhile opens another.
    pub struct Controller(File);

    impl Controller {
        /// # Errors
        /// The state of the driver when it is anything but ready, and what opening it failed with.
        pub fn open() -> io::Result<Self> {
            let paths = interfaces()?;
            let driver = Driver::of(installed_version(), !paths.is_empty());
            let ([path], Driver::Ready) = (paths.as_slice(), &driver) else {
                return Err(if driver == Driver::Ready {
                    io::Error::other("more than one usbip-win2 host controller")
                } else {
                    io::Error::new(io::ErrorKind::NotFound, driver.to_string())
                });
            };
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .open(path)
                .map(Self)
        }

        /// One call, answered into `data`: `input` bytes of it go in, up to `output` come back.
        /// Answers how many did.
        fn call<T>(
            &self,
            code: u32,
            data: &mut T,
            input: usize,
            output: usize,
        ) -> windows_core::Result<usize> {
            assert!(input <= size_of::<T>() && output <= size_of::<T>());
            let length = |bytes: usize| u32::try_from(bytes).unwrap_or(0);
            let mut returned = 0;
            let data: *mut T = data;
            // SAFETY: the handle is open as long as `self`. The driver copies the input before it
            // writes the output (`METHOD_BUFFERED`), so both may be the same memory, and both
            // lengths are within it. Every `T` here is made of integers, for which any bytes the
            // driver writes are a value.
            unsafe {
                DeviceIoControl(
                    HANDLE(self.0.as_raw_handle()),
                    code,
                    Some(data.cast_const().cast()),
                    length(input),
                    (output > 0).then_some(data.cast()),
                    length(output),
                    Some(&raw mut returned),
                    None,
                )
            }?;
            Ok(returned as usize)
        }

        /// Attach the device at `location`, once. Returns when the driver has connected to the
        /// server there, imported the device and plugged it in, so the server has to run on
        /// another thread.
        ///
        /// # Errors
        /// The driver's error ([`super::Refusal`]).
        pub fn plug_in(&self, location: Location) -> windows_core::Result<Port> {
            let mut request = PlugIn::new(location);
            self.call(
                PLUGIN_HARDWARE_ONCE,
                &mut request,
                size_of::<PlugIn>(),
                PLUG_IN_ANSWER,
            )?;
            request
                .port()
                .ok_or_else(|| windows::Win32::Foundation::E_UNEXPECTED.into())
        }

        /// Unplug the device on `port`. The caller has made sure that it is its own.
        ///
        /// # Errors
        /// The driver's error; no device on the port is one.
        pub fn plug_out(&self, port: Port) -> windows_core::Result<()> {
            let mut request = PlugOut::new(port);
            self.call(PLUGOUT_HARDWARE, &mut request, size_of::<PlugOut>(), 0)
                .map(|_| ())
        }

        /// Every device the controller has imported.
        ///
        /// # Errors
        /// The driver's error.
        pub fn imported(&self) -> windows_core::Result<Vec<Imported>> {
            let mut list = ImportedList::boxed();
            let written = self.call(
                GET_IMPORTED_DEVICES,
                &mut *list,
                size_of::<u32>(),
                size_of::<ImportedList>(),
            )?;
            list.devices(written)
                .ok_or_else(|| windows::Win32::Foundation::E_UNEXPECTED.into())
        }

        /// Cancel the driver's attempts to attach the device at `location` again. Answers how many
        /// there were.
        ///
        /// # Errors
        /// The driver's error.
        pub fn stop_attempts(&self, location: Location) -> windows_core::Result<i32> {
            let mut request = StopAttempts::new(location);
            let size = size_of::<StopAttempts>();
            self.call(STOP_ATTACH_ATTEMPTS, &mut request, size, size)?;
            Ok(request.count())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Read only, and right with the driver and without it.
        #[test]
        fn the_driver_is_looked_for() {
            let state = driver().expect("the device list");
            assert_eq!(state == Driver::Missing, {
                installed_version().is_none() && interfaces().expect("again").is_empty()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_that_would_unplug_everything_cannot_be_made() {
        for number in [0, -1, -2, i32::MIN] {
            assert_eq!(Port::new(number), None);
        }
        let port = Port::new(7).expect("positive");
        assert_eq!(PlugOut::new(port), PlugOut { size: 8, port: 7 });
    }

    #[test]
    fn an_attach_names_our_server_and_the_safe_way_of_receiving() {
        let request = PlugIn::new(Location { service: 50_123 });
        assert_eq!(request.size, 1124);
        assert_eq!(request.wsk_events, 1);
        assert_eq!(text(&request.location.bus_id), "1-1");
        assert_eq!(text(&request.location.service), "50123");
        assert_eq!(text(&request.location.host), "127.0.0.1");
        assert_eq!(request.serial, [0; 16]);
        assert_eq!((request.location.port, request.location.hash), (0, 0));
        assert_eq!(request.port(), None);
    }

    /// The driver takes a request without a location for one to cancel everybody's attempts.
    #[test]
    fn a_cancellation_always_has_its_location() {
        let request = StopAttempts::new(Location { service: 1 });
        assert_eq!(request.size, 1108);
        for field in [
            &request.location.bus_id[..],
            &request.location.service,
            &request.location.host,
        ] {
            assert_ne!(field[0], 0);
        }
    }

    #[test]
    fn a_field_always_ends_with_a_zero() {
        assert_eq!(field::<4>("abcdef"), *b"abc\0");
        assert_eq!(field::<4>("ab"), *b"ab\0\0");
        assert_eq!(text(b"abc"), "abc");
        assert_eq!(text(b""), "");
    }

    #[test]
    fn the_list_is_read_as_far_as_it_was_written() {
        let mut list = ImportedList::boxed();
        assert_eq!(list.size, 1136);
        list.devices[0].location = Location { service: 4000 }.raw();
        list.devices[0].location.port = 3;
        list.devices[0].vendor = 0x1209;
        list.devices[0].product = 1;
        list.devices[1].location = list.devices[0].location;
        list.devices[1].location.port = 4;
        list.devices[1].location.host = field("192.0.2.7");
        assert_eq!(list.devices(4), Some(vec![]));
        let one = list.devices(4 + 1132).expect("whole");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].port.number(), 3);
        assert_eq!((one[0].vendor, one[0].product), (0x1209, 1));
        assert_eq!(one[0].location(), Some(Location { service: 4000 }));
        let two = list.devices(4 + 2 * 1132).expect("whole");
        assert_eq!(two[1].location(), None);
        // Torn, short, and longer than the room.
        assert_eq!(list.devices(4 + 1131), None);
        assert_eq!(list.devices(3), None);
        assert_eq!(list.devices(4 + 65 * 1132), None);
    }

    #[test]
    fn only_the_known_version_is_ready() {
        let of = |version: Option<&str>, running| Driver::of(version.map(Into::into), running);
        assert_eq!(of(None, false), Driver::Missing);
        assert_eq!(of(Some("0.9.8.1"), true), Driver::Ready);
        assert!(matches!(
            of(Some("0.9.8.1"), false),
            Driver::NotRunning { .. }
        ));
        for other in ["0.9.8.0", "0.9.8.2", "0.9.8.10", "0.9.7.8", ""] {
            for running in [true, false] {
                assert!(matches!(
                    of(Some(other), running),
                    Driver::Unsupported { .. }
                ));
            }
        }
        assert!(matches!(of(None, true), Driver::Unsupported { .. }));
        assert!(Driver::Missing.to_string().contains("driver not found"));
    }

    #[test]
    fn the_drivers_errors_are_told_apart() {
        assert_eq!(Refusal::of(0xE100_0004), Refusal::PortsFull);
        assert_eq!(Refusal::of(0xE100_0005), Refusal::Incompatible);
        assert_eq!(Refusal::of(0xE100_0002), Refusal::Incompatible);
        assert_eq!(Refusal::of(0xE100_0003), Refusal::Other);
        assert_eq!(Refusal::of(0xE102_0004), Refusal::Other);
        // ERROR_CONNECTION_REFUSED, as an HRESULT and bare.
        assert_eq!(Refusal::of(0x8007_04C9), Refusal::Other);
        assert_eq!(Refusal::of(1225), Refusal::Other);
    }
}
