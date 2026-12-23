//! One attached microphone, from the attach to an orderly detach.
//!
//! The order matters both ways. The server listens before the driver is asked to connect, and the
//! driver is asked on a thread of its own, since its call returns only when the server has
//! answered. At the end the device is unplugged first and the connection closed last: a driver
//! whose connection breaks under it takes the device for lost and keeps trying to have it back,
//! for hours.

use std::io;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use crate::clock::Clock;
use crate::server::{Config, Observer, Server};
use crate::source::FrameSource;
use crate::vhci::{Controller, Location, Port, Refusal};

/// How long the attach may take.
const ATTACH: Duration = Duration::from_secs(10);
/// How long it may take to fail once the server is gone.
const ABANDON: Duration = Duration::from_secs(5);

/// Why there is no microphone.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// The driver is missing, not running, of another version, or will not open.
    #[error("{0}")]
    Driver(io::Error),
    #[error("the USB/IP server: {0}")]
    Server(io::Error),
    /// The driver would not attach the device.
    #[error("usbip-win2 refused the attach ({code:#010x}): {message}")]
    Refused {
        refusal: Refusal,
        code: u32,
        message: String,
    },
    #[error("usbip-win2 did not finish the attach in {} s", ATTACH.as_secs())]
    Timeout,
}

/// The attached microphone.
pub struct Session {
    server: Server,
    location: Location,
    port: Port,
    closed: bool,
}

impl Session {
    /// Start a server and have the driver attach its device. Blocks for up to ten seconds, so not
    /// for a thread that must not.
    ///
    /// # Errors
    /// [`OpenError`]; nothing is left behind.
    pub fn open(
        config: &Config,
        source: Box<dyn FrameSource>,
        clock: Arc<dyn Clock>,
        observer: Arc<dyn Observer>,
    ) -> Result<Self, OpenError> {
        // First, so that without the driver nothing is started at all.
        let controller = Controller::open().map_err(OpenError::Driver)?;
        let mut server =
            Server::start(config, source, clock, observer).map_err(OpenError::Server)?;
        let location = Location {
            service: server.port(),
        };
        let (done, attached) = mpsc::channel();
        std::thread::Builder::new()
            .name("usbmic-attach".into())
            .spawn(move || {
                let _ = done.send(controller.plug_in(location));
            })
            .map_err(OpenError::Server)?;
        let result = attached.recv_timeout(ATTACH);
        if let Ok(Ok(port)) = result {
            log::info!(
                "USB microphone: attached on port {} from 127.0.0.1:{}",
                port.number(),
                location.service
            );
            return Ok(Self {
                server,
                location,
                port,
                closed: false,
            });
        }
        // Without the server the attach fails, if it has not yet; if it came through after all,
        // the device goes again.
        server.stop();
        let error = match result {
            Ok(Err(error)) => {
                let code = error.code().0.cast_unsigned();
                OpenError::Refused {
                    refusal: Refusal::of(code),
                    code,
                    message: error.message(),
                }
            }
            _ => {
                if let Ok(Ok(port)) = attached.recv_timeout(ABANDON)
                    && let Err(error) = unplug(location, port)
                {
                    log::warn!("USB microphone: a late attach could not be undone: {error}");
                }
                OpenError::Timeout
            }
        };
        if let Err(error) = stop_attempts(location) {
            log::warn!("USB microphone: cancelling the attach: {error}");
        }
        Err(error)
    }

    /// The port of the virtual hub the microphone is on.
    #[must_use]
    pub const fn port(&self) -> Port {
        self.port
    }

    /// The server's port, by which the driver knows the device. Kept across a crash, it is what
    /// [`clean_up`] needs.
    #[must_use]
    pub const fn service(&self) -> u16 {
        self.location.service
    }

    /// Whether the driver has let go of the device: someone detached it, or the driver found
    /// something wrong. The session is to be closed all the same, which stops the driver from
    /// trying to have the device back.
    #[must_use]
    pub fn lost(&self) -> bool {
        self.server.ended()
    }

    /// Detach the microphone. Dropping the session does the same and only logs what fails.
    ///
    /// # Errors
    /// What unplugging the device failed with. The connection is closed in any case, which takes
    /// the device away as well.
    pub fn close(mut self) -> io::Result<()> {
        self.end()
    }

    fn end(&mut self) -> io::Result<()> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        let lost = self.lost();
        let unplugged = unplug(self.location, self.port);
        let mut stopped = stop_attempts(self.location);
        self.server.stop();
        if lost {
            // The driver detaches a lost device on a thread of its own and only then begins to
            // try again: once more, when it has.
            std::thread::sleep(Duration::from_secs(1));
            stopped = stop_attempts(self.location);
        }
        unplugged.and(stopped.map(|_| ()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(error) = self.end() {
            log::warn!("USB microphone: detaching: {error}");
        }
    }
}

/// Unplug the device on `port` if it is still the one from `location`: ports are given out anew,
/// and by now it may be another program's.
fn unplug(location: Location, port: Port) -> io::Result<()> {
    let controller = Controller::open()?;
    let ours = controller
        .imported()?
        .iter()
        .any(|device| device.port == port && device.location() == Some(location));
    if ours {
        controller.plug_out(port)?;
    }
    Ok(())
}

fn stop_attempts(location: Location) -> io::Result<i32> {
    Ok(Controller::open()?.stop_attempts(location)?)
}

/// What [`clean_up`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Ports of the virtual hub that were freed.
    pub unplugged: Vec<i32>,
    /// Attempts to attach again that were cancelled.
    pub cancelled: i32,
}

/// Take away what a process that ended without [`Session::close`] left behind: every device from a
/// server on this machine with these ids, and the driver's attempts to have those at the server
/// ports `services` back. It cannot tell a dead process's device from a living one's: it is for
/// the start, before anything is attached.
///
/// # Errors
/// When the driver is not ready, or refuses.
pub fn clean_up(vendor: u16, product: u16, services: &[u16]) -> io::Result<Cleaned> {
    let controller = Controller::open()?;
    let mut cleaned = Cleaned::default();
    let mut locations: Vec<Location> = services
        .iter()
        .map(|service| Location { service: *service })
        .collect();
    for device in controller.imported()? {
        if (device.vendor, device.product) != (vendor, product) {
            continue;
        }
        let Some(location) = device.location() else {
            continue;
        };
        controller.plug_out(device.port)?;
        cleaned.unplugged.push(device.port.number());
        if !locations.contains(&location) {
            locations.push(location);
        }
    }
    for location in locations {
        cleaned.cancelled += controller.stop_attempts(location)?;
    }
    Ok(cleaned)
}
