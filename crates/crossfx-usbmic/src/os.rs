//! What the server asks of Windows: the clocks, a wait that ends to the tenth of a millisecond, the
//! scheduling class of an audio thread, and who is at the other end of a connection.
#![allow(unsafe_code)]

use std::net::{Shutdown, SocketAddrV4, TcpStream};
use std::os::windows::io::{AsRawHandle, AsRawSocket, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, NO_ERROR, WAIT_OBJECT_0};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
};
use windows::Win32::System::IO::CancelIoEx;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects,
};
use windows::Win32::System::WindowsProgramming::{QueryInterruptTime, QueryInterruptTimePrecise};
use windows_core::w;

use crate::clock::{Hns, SECOND};

/// The performance counter, in 100-nanosecond units: what WASAPI's packets are stamped with.
pub(crate) fn performance_counter() -> Hns {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0;
        // SAFETY: the out-pointer is a local. The call cannot fail on any Windows since XP.
        let _ = unsafe { QueryPerformanceFrequency(&raw mut frequency) };
        frequency.max(1)
    });
    let mut ticks = 0;
    // SAFETY: as above.
    let _ = unsafe { QueryPerformanceCounter(&raw mut ticks) };
    // In parts, so that no uptime makes the product overflow.
    ticks / frequency * SECOND + ticks % frequency * SECOND / frequency
}

/// The time since the start of Windows, read exactly.
pub(crate) fn interrupt_time() -> Hns {
    // SAFETY: the call takes nothing and returns a number.
    Hns::try_from(unsafe { QueryInterruptTimePrecise() }).unwrap_or(Hns::MAX)
}

/// The same as of the last timer interrupt.
pub(crate) fn coarse_interrupt_time() -> Hns {
    // SAFETY: as above.
    Hns::try_from(unsafe { QueryInterruptTime() }).unwrap_or(Hns::MAX)
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: called with handles fresh from the call that created them, which nothing else closes.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// A wait for a moment on the performance counter that another thread can cut short.
pub(crate) struct Alarm {
    wake: OwnedHandle,
    timer: OwnedHandle,
}

impl Alarm {
    pub(crate) fn new() -> std::io::Result<Self> {
        // SAFETY: no attributes and no name; an auto-reset event, not signalled.
        let wake = owned(unsafe { CreateEventW(None, false, false, None) }?);
        // SAFETY: no attributes and no name; the access is a timer's.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        // A Windows from before the fine timers (1803) still has the coarse ones.
        // SAFETY: as above.
        .or_else(|_| unsafe { CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0) })?;
        Ok(Self {
            wake,
            timer: owned(timer),
        })
    }

    /// End the wait under way, or the next one.
    pub(crate) fn ring(&self) {
        // SAFETY: the event is alive as long as `self`.
        let _ = unsafe { SetEvent(raw(&self.wake)) };
    }

    /// Sleep for `duration`, or until [`Self::ring`]; without a duration, until then.
    pub(crate) fn sleep(&self, duration: Option<Hns>) {
        let handles = [raw(&self.wake), raw(&self.timer)];
        let count = match duration {
            Some(duration) => {
                // A negative time is relative; zero would be the year 1601.
                let due = -duration.max(1);
                // SAFETY: the timer is alive; `due` is a local; no completion routine.
                let set = unsafe {
                    SetWaitableTimer(raw(&self.timer), &raw const due, 0, None, None, false)
                };
                if set.is_err() {
                    // Never seen. The caller comes back at once, and the pace holds.
                    return;
                }
                2
            }
            None => 1,
        };
        // SAFETY: both handles are alive as long as `self`.
        let ended = unsafe { WaitForMultipleObjects(&handles[..count], false, INFINITE) };
        debug_assert!(ended.0 < WAIT_OBJECT_0.0 + 2, "{ended:?}");
    }
}

/// The calling thread in MMCSS's "Pro Audio" class, until dropped.
pub(crate) struct ProAudio(HANDLE);

impl ProAudio {
    pub(crate) fn join() -> Option<Self> {
        let mut index = 0;
        // SAFETY: the name is a static string; `index` is a local.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut index) } {
            Ok(handle) => Some(Self(handle)),
            Err(error) => {
                log::warn!("MMCSS would not take the USB microphone's thread: {error}");
                None
            }
        }
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        // SAFETY: the handle this thread was given, reverted once and by this thread: the value
        // is a local of the function that made it, and is not `Send`.
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

/// End a connection, for every thread that is reading from it or writing to it. Shutting it down is
/// not enough on Windows: a read already waiting goes on waiting until the peer closes its side as
/// well, two minutes if it never does.
pub(crate) fn hang_up(stream: &TcpStream) {
    // First, so that a read which has not begun yet ends at once.
    let _ = stream.shutdown(Shutdown::Both);
    // A socket is a handle as wide as a pointer.
    let socket = HANDLE(stream.as_raw_socket() as *mut _);
    // SAFETY: the socket is open as long as `stream`. No one here has overlapped calls under way,
    // whose buffers a cancellation would leave to their owner: every call is a blocking one.
    // It fails when there is nothing to cancel, which is as good.
    let _ = unsafe { CancelIoEx(socket, None) };
}

/// The process the kernel's own sockets belong to.
pub(crate) const SYSTEM_PROCESS: u32 = 4;

/// The process at the other end of a loopback connection: the owner of the row whose local end is
/// `peer` and whose remote end is `local`. `None` when the table has no such row.
pub(crate) fn peer_process(peer: SocketAddrV4, local: SocketAddrV4) -> Option<u32> {
    // The table can miss a row while other connections come and go, so it is read more than once.
    (0..3).find_map(|_| {
        connections().into_iter().find_map(|row| {
            let is = |address: u32, port: u32, end: SocketAddrV4| {
                // Both are in network order in memory; the port is in the low half.
                address.to_ne_bytes() == end.ip().octets()
                    && port.to_ne_bytes()[..2] == end.port().to_be_bytes()
            };
            let found = is(row.dwLocalAddr, row.dwLocalPort, peer)
                && is(row.dwRemoteAddr, row.dwRemotePort, local);
            found.then_some(row.dwOwningPid)
        })
    })
}

/// The machine's IPv4 connections.
fn connections() -> Vec<MIB_TCPROW_OWNER_PID> {
    const AF_INET: u32 = 2;
    const COUNT: usize = size_of::<u32>();
    const ROW: usize = size_of::<MIB_TCPROW_OWNER_PID>();
    let mut size = 32 * 1024;
    // The table grows between the call that says its size and the next: ask again with room.
    for _ in 0..8 {
        // Words, for the rows' alignment.
        let mut table = vec![0_u32; (size as usize).div_ceil(COUNT)];
        // SAFETY: `table` has at least `size` bytes, and both outlive the call.
        let result = unsafe {
            GetExtendedTcpTable(
                Some(table.as_mut_ptr().cast()),
                &raw mut size,
                false,
                AF_INET,
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        if result == NO_ERROR.0 {
            // A count, then the rows: six words each, as many as there is room for at most.
            return table[1..]
                .as_chunks::<{ ROW / COUNT }>()
                .0
                .iter()
                .take(table[0] as usize)
                .map(|row| MIB_TCPROW_OWNER_PID {
                    dwState: row[0],
                    dwLocalAddr: row[1],
                    dwLocalPort: row[2],
                    dwRemoteAddr: row[3],
                    dwRemotePort: row[4],
                    dwOwningPid: row[5],
                })
                .collect();
        }
        if result != ERROR_INSUFFICIENT_BUFFER.0 {
            log::warn!("the connection table: error {result}");
            break;
        }
        size += 64 * 1024;
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::MILLISECOND;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

    #[test]
    fn the_alarm_ends_by_itself_and_by_hand() {
        let alarm = Alarm::new().expect("an alarm");
        let began = performance_counter();
        alarm.sleep(Some(5 * MILLISECOND));
        assert!(performance_counter() - began >= 4 * MILLISECOND);
        alarm.ring();
        alarm.sleep(None);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                alarm.ring();
            });
            alarm.sleep(None);
        });
        assert!(performance_counter() - began >= 14 * MILLISECOND);
    }

    #[test]
    fn a_connections_owner_is_found() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
        let (server, _) = listener.accept().expect("accept");
        let v4 = |address: SocketAddr| match address {
            SocketAddr::V4(address) => address,
            SocketAddr::V6(_) => panic!("IPv6"),
        };
        let peer = v4(server.peer_addr().expect("peer"));
        let local = v4(server.local_addr().expect("local"));
        assert_eq!(peer_process(peer, local), Some(std::process::id()));
        assert_eq!(
            peer_process(SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 1), local),
            None
        );
        drop(client);
    }
}
