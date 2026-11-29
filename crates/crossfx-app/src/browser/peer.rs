//! Who is on the other end of a loopback connection (review findings pa1, pa2 and pc1 of wave
//! B1): another OS user's program shares `127.0.0.1` with this user's browser, and must never get
//! an answer — not the proof `S` behind a `K` it learned by squatting a candidate port, and not
//! the filled script under a live install nonce it read from a launched browser's command line.
//!
//! - **Linux:** the kernel's socket tables (`/proc/net/tcp`, `/proc/net/tcp6`) name the owner of
//!   every socket of this network namespace, the client's included; a connection from another
//!   user is dropped unanswered. Reading them needs no privilege.
//!   Anything the tables do not answer — unreadable, or no row for the connection — is let
//!   through: another user's socket on this loopback is always in them, so only a fault of this
//!   check could give that, and the check must never be what stops the user's own browser.
//! - **Windows** (the owner's answer (б) to pa1, 2026-11-23): the TCP table
//!   (`GetExtendedTcpTable`, `TCP_TABLE_OWNER_MODULE_CONNECTIONS`) names the process holding the
//!   client's socket and when the socket was made; that process's token names its user, compared
//!   with this process's own (`win::peer`). Here the check **fails closed**: a connection is
//!   answered only when its client process is proven to be this user's. A standard user cannot
//!   open another account's process at all, so "could not read it" is what another user's
//!   program normally gives, and a check that let it through would stop nobody. Every refusal
//!   of that kind is [`Peer::Unproven`], with its reason: no live row (a row of the same ends
//!   that names no live connection is passed over: one in `TIME_WAIT` or `DELETE_TCB`, or one
//!   held by process id 0, whatever its state), more than one, a system process (id 4), a
//!   process or token that could not be read, or a process made after the socket — a process
//!   id reused once the socket's own process had gone, which says nothing about the socket's
//!   user. The cost: a client CrossFX cannot inspect is refused too — a program run elevated
//!   beside a CrossFX that is not may be (for example Firefox run as administrator, whose
//!   sockets its elevated main process holds; in Brave and Edge, the two Chromium browsers
//!   measured, the sockets belong to the network service, which a standard token could read
//!   with the browser's main process elevated — `windows-probe.md` of review round 5), and so
//!   is a security product that proxies local connections.
//!
//! On both systems a program of this same user — in a sandbox (Flatpak, Snap) or behind a WSL or
//! Docker port forward — is this user's and is served: the residual risk design §7.3 states.

use std::net::TcpStream;
use std::sync::atomic::{AtomicU16, Ordering};

/// What the check found for one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// The client's socket belongs to this process's user: served.
    SameUser,
    /// It is proven to belong to another user: no answer.
    OtherUser,
    /// Linux only: the tables did not say: served (see the module's documentation).
    Unknown,
    /// Windows only: the client could not be proven this user's: no answer.
    Unproven(Unproven),
}

/// Why a client on Windows could not be proven this user's. Each says only what failed: never a
/// process id, a name, a path or a SID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unproven {
    /// The TCP table could not be read.
    Table,
    /// The table has no row for the client's end of this connection.
    NoRow,
    /// The client's rows name no program: the one live row is the system process's (id 4), or
    /// every row of the same ends is passed over as naming no live connection — closed
    /// (`TIME_WAIT`), being deleted (`DELETE_TCB`), or held by the idle process (id 0, whatever
    /// its state).
    System,
    /// The client's process could not be opened, or its times not read: what another account's
    /// process gives a standard user.
    Process,
    /// The process's token, or its user, could not be read: what an elevated process gives a
    /// CrossFX that is not.
    Token,
    /// This process's own user could not be read.
    Me,
    /// The process was made after the socket, or the row gives no time: its id was reused once
    /// the socket's own process had gone, and its user says nothing about the socket's.
    Reused,
    /// The table has more than one live row for the client's end of this connection: which
    /// process holds it is not known. (A live connection's ends are unique, so this is a fault
    /// of the table, never what an honest client gives.)
    Ambiguous,
}

/// The reasons already logged in this run, one bit each ([`Unproven::log_once_to`]): the mask
/// [`super::Server::start`] gives its connections to log against.
pub(super) static LOGGED: AtomicU16 = AtomicU16::new(0);

impl Unproven {
    /// The reason, as the log gives it.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Table => "the TCP table could not be read",
            Self::NoRow => "the TCP table has no row for the client",
            Self::System => "the TCP table names no program for the client",
            Self::Process => "the client's process could not be opened",
            Self::Token => "the client's process token could not be read",
            Self::Me => "this process's own user could not be read",
            Self::Reused => "the client's process id was reused after its socket was made",
            Self::Ambiguous => "the TCP table has more than one live row for the client",
        }
    }

    /// Log the reason once per run: a hostile program can make refusals as fast as it connects,
    /// and the log must not grow with them. The count is in the status (`unidentified_clients`).
    /// `logged` holds the reasons already logged: [`LOGGED`] for the server, a mask of their
    /// own for the tests (review finding v6-1).
    pub(super) fn log_once_to(self, logged: &AtomicU16) {
        self.log_once_in(logged, |line| log::warn!("{line}"));
    }

    /// [`Self::log_once_to`], writing the line with `write`: the first refusal of each reason is
    /// written, every later one of the same reason is not.
    fn log_once_in(self, logged: &AtomicU16, write: impl FnOnce(&str)) {
        let bit = self.bit();
        if logged.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            write(&format!(
                "browser server: a connection was refused: {} (logged once; status: \
                 speed_mode.browser.unidentified_clients)",
                self.reason()
            ));
        }
    }

    /// The reason's bit in a mask of reasons.
    pub(super) const fn bit(self) -> u16 {
        1_u16 << (self as u16)
    }
}

/// Who is on the other end of `stream`, an accepted loopback connection.
#[must_use]
pub fn of(stream: &TcpStream) -> Peer {
    #[cfg(target_os = "linux")]
    {
        linux::of(stream)
    }
    #[cfg(windows)]
    {
        windows::of(stream)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = stream;
        Peer::Unknown
    }
}

#[cfg(windows)]
mod windows {
    use std::net::TcpStream;

    use super::{Peer, Unproven, judge_windows};
    use crate::win::peer;

    pub fn of(stream: &TcpStream) -> Peer {
        let (Ok(server), Ok(client)) = (stream.local_addr(), stream.peer_addr()) else {
            return Peer::Unproven(Unproven::NoRow);
        };
        let Some(table) = peer::tcp_table() else {
            return Peer::Unproven(Unproven::Table);
        };
        judge_windows(&table, client, server, peer::own_user(), |pid| {
            peer::process(pid).map(|process| (process.user, process.created))
        })
    }
}

/// The offset of the first row in a `MIB_TCPTABLE_OWNER_MODULE`: a `u32` count, then the rows at
/// their 8-byte alignment.
#[cfg(any(windows, test))]
pub(crate) const ROWS_AT: usize = 8;

/// The size of one `MIB_TCPROW_OWNER_MODULE`: state, local address, local port, remote address,
/// remote port, process id (`u32` each), the socket's creation time (`i64`), 16 `u64`s of module
/// information.
#[cfg(any(windows, test))]
pub(crate) const ROW_BYTES: usize = 160;

/// How much later than its socket a client's process may seem to have been made and still count
/// as the socket's own, in 100 ns units (1 ms). Both times are the system clock's, kept to well
/// under a millisecond (measured on Windows 11: sockets 0.3 ms apart carry times 0.3 ms apart,
/// and a process's own first socket a few milliseconds after its creation time; `fix-5.md`), so
/// this only absorbs rounding. A process id reused within it would need the socket's own process
/// to have exited and its id to have been handed out again within that millisecond. The one
/// honest client it can refuse: a process made shortly before the clock was set back, for its
/// sockets made until the clock has caught up again.
#[cfg(any(windows, test))]
const SAME_PROCESS_TOLERANCE: i64 = 10_000;

/// One row of the table: the ends of one connection as the process at its local end sees them.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    /// The connection's state (`MIB_TCP_STATE`: 5 established, 11 `TIME_WAIT`, …).
    state: u32,
    local: std::net::SocketAddrV4,
    remote: std::net::SocketAddrV4,
    pid: u32,
    /// When the socket was made (a `FILETIME`: 100 ns since 1601, UTC); 0 when not given.
    created: i64,
}

/// The rows of a `MIB_TCPTABLE_OWNER_MODULE` as Windows stores it: the count, the state and the
/// process id in the machine's (little-endian) order, each address as an `in_addr` (network
/// order, byte for byte), each port in the low 16 bits of its `u32` in network order. Only the
/// rows the bytes hold in full are read, whatever the count says.
#[cfg(any(windows, test))]
fn rows(table: &[u8]) -> impl Iterator<Item = Row> + '_ {
    use std::net::{Ipv4Addr, SocketAddrV4};
    let count = table
        .first_chunk::<4>()
        .map_or(0, |&bytes| u32::from_le_bytes(bytes)) as usize;
    let (whole, _) = table
        .get(ROWS_AT..)
        .unwrap_or_default()
        .as_chunks::<ROW_BYTES>();
    whole.iter().take(count).map(|row| {
        let word = |offset: usize| {
            [
                row[offset],
                row[offset + 1],
                row[offset + 2],
                row[offset + 3],
            ]
        };
        let end = |offset: usize| {
            SocketAddrV4::new(
                Ipv4Addr::from(word(offset)),
                u16::from_be_bytes([row[offset + 4], row[offset + 5]]),
            )
        };
        let mut created = [0_u8; 8];
        created.copy_from_slice(&row[24..32]);
        Row {
            state: u32::from_le_bytes(word(0)),
            local: end(4),
            remote: end(12),
            pid: u32::from_le_bytes(word(20)),
            created: i64::from_le_bytes(created),
        }
    })
}

/// `MIB_TCP_STATE_TIME_WAIT`: a closed connection the system keeps for a while, process id 0.
#[cfg(any(windows, test))]
const TIME_WAIT: u32 = 11;
/// `MIB_TCP_STATE_DELETE_TCB`: a connection being deleted.
#[cfg(any(windows, test))]
const DELETE_TCB: u32 = 12;

/// Who is on the other end on Windows, from the TCP table's bytes: the live row whose local end
/// is `client` and whose remote end is `server` names the client's process; `user_of` gives that
/// process's user and creation time, `me` this process's user. A row of the same ends that
/// names no live connection — one in `TIME_WAIT` (a closed earlier connection, which may be
/// listed before the live one: review finding v5-1) or `DELETE_TCB`, or one held by process
/// id 0 whatever its state — is passed over: it names no process of the connection, so it can
/// neither prove nor disprove anything. Fails closed: anything short of a proof is
/// [`Peer::Unproven`], more than one live row included.
#[cfg(any(windows, test))]
fn judge_windows<U, M>(
    table: &[u8],
    client: std::net::SocketAddr,
    server: std::net::SocketAddr,
    me: Option<&M>,
    user_of: impl FnOnce(u32) -> Result<(U, i64), Unproven>,
) -> Peer
where
    U: PartialEq<M>,
    M: ?Sized,
{
    use std::net::SocketAddr;
    // The server binds `127.0.0.1` only: both ends are IPv4, and only the IPv4 table is read.
    let (SocketAddr::V4(client), SocketAddr::V4(server)) = (client, server) else {
        return Peer::Unproven(Unproven::NoRow);
    };
    let mut matching = rows(table)
        .filter(|row| row.local == client && row.remote == server)
        .peekable();
    if matching.peek().is_none() {
        return Peer::Unproven(Unproven::NoRow);
    }
    let mut live =
        matching.filter(|row| row.pid != 0 && !matches!(row.state, TIME_WAIT | DELETE_TCB));
    let Some(row) = live.next() else {
        return Peer::Unproven(Unproven::System);
    };
    if live.next().is_some() {
        return Peer::Unproven(Unproven::Ambiguous);
    }
    if row.pid == 4 {
        return Peer::Unproven(Unproven::System);
    }
    let Some(me) = me else {
        return Peer::Unproven(Unproven::Me);
    };
    let (user, created) = match user_of(row.pid) {
        Ok(found) => found,
        Err(why) => return Peer::Unproven(why),
    };
    if row.created <= 0 || created > row.created.saturating_add(SAME_PROCESS_TOLERANCE) {
        return Peer::Unproven(Unproven::Reused);
    }
    if user == *me {
        Peer::SameUser
    } else {
        Peer::OtherUser
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::net::TcpStream;

    use super::{Peer, judge};

    pub fn of(stream: &TcpStream) -> Peer {
        let (Ok(server), Ok(client)) = (stream.local_addr(), stream.peer_addr()) else {
            return Peer::Unknown;
        };
        let tables: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|table| std::fs::read_to_string(table).ok())
            .collect();
        let peer = judge(&tables, client, server);
        if peer == Peer::Unknown {
            log::debug!("browser server: the socket tables do not name both ends of {client}");
        }
        peer
    }
}

/// Who is on the other end, from the kernel's socket tables: the owner of the client's socket
/// against the owner of this server's own end of the same connection, which this process holds.
/// That end's owner is exactly the user the kernel gives this process's sockets: not the owner of
/// `/proc/self`, which is root for a process that is not dumpable (review finding N2), so that a
/// lookup of "me" elsewhere could take the user's own browser for another user. Either end not
/// found: [`Peer::Unknown`], served.
#[cfg(any(target_os = "linux", test))]
fn judge<T: AsRef<str>>(
    tables: &[T],
    client: std::net::SocketAddr,
    server: std::net::SocketAddr,
) -> Peer {
    let find = |local, remote| {
        tables
            .iter()
            .find_map(|table| owner_in(table.as_ref(), local, remote))
    };
    match (find(client, server), find(server, client)) {
        (Some(owner), Some(me)) if owner == me => Peer::SameUser,
        (Some(_), Some(_)) => Peer::OtherUser,
        _ => Peer::Unknown,
    }
}

/// The owner of the socket whose local end is `client` and remote end is `server`, in the text of
/// one of the kernel's socket tables (`/proc/net/tcp` or `/proc/net/tcp6`).
#[cfg(any(target_os = "linux", test))]
fn owner_in(
    table: &str,
    client: std::net::SocketAddr,
    server: std::net::SocketAddr,
) -> Option<u32> {
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (local, remote, uid) = (fields.get(1)?, fields.get(2)?, fields.get(7)?);
        (table_address(local)? == client && table_address(remote)? == server)
            .then(|| uid.parse().ok())
            .flatten()
    })
}

/// One `ADDRESS:PORT` of a socket table: the address as the kernel keeps it (network order,
/// printed as host-order 32-bit words), the port in plain hex. An IPv4 address mapped into IPv6
/// is given as IPv4, as the accepted socket names it.
#[cfg(any(target_os = "linux", test))]
fn table_address(text: &str) -> Option<std::net::SocketAddr> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    let (address, port) = text.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |hex: &str| u32::from_str_radix(hex, 16).ok().map(u32::to_ne_bytes);
    let ip = match address.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(address)?)),
        32 => {
            let mut bytes = [0_u8; 16];
            for index in 0..4 {
                bytes[index * 4..index * 4 + 4]
                    .copy_from_slice(&word(address.get(index * 8..index * 8 + 8)?)?);
            }
            let v6 = Ipv6Addr::from(bytes);
            v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    /// A host-order word of the kernel's tables for `a.b.c.d` on this machine.
    fn word(a: u8, b: u8, c: u8, d: u8) -> String {
        format!("{:08X}", u32::from_ne_bytes([a, b, c, d]))
    }

    fn table(rows: &[(String, String, u32)]) -> String {
        let mut text =
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   \
                        uid  timeout inode\n"
                .to_owned();
        for (index, (local, remote, uid)) in rows.iter().enumerate() {
            text.push_str(&format!(
                "{index:4}: {local} {remote} 01 00000000:00000000 00:00000000 00000000 {uid:5} \
                 0 {} 1 0000000000000000 20 4 30 10 -1\n",
                1000 + index
            ));
        }
        text
    }

    #[test]
    fn the_owner_of_the_clients_socket_is_found_by_both_ends() {
        let lo = word(127, 0, 0, 1);
        let server: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let client: SocketAddr = "127.0.0.1:51000".parse().unwrap();
        let text = table(&[
            // The server's own end of the same connection, owned by us.
            (format!("{lo}:9C40"), format!("{lo}:C738"), 1000),
            // Another connection to the server from another port.
            (format!("{lo}:C739"), format!("{lo}:9C40"), 1000),
            // The client's end: another user.
            (format!("{lo}:C738"), format!("{lo}:9C40"), 1001),
        ]);
        assert_eq!(owner_in(&text, client, server), Some(1001));
        let elsewhere: SocketAddr = "127.0.0.1:51002".parse().unwrap();
        assert_eq!(owner_in(&text, elsewhere, server), None);
        // Another loopback address is another socket.
        let other_lo: SocketAddr = "127.0.0.2:51000".parse().unwrap();
        assert_eq!(owner_in(&text, other_lo, server), None);
    }

    #[test]
    fn an_ipv4_client_on_an_ipv6_socket_is_found_in_tcp6() {
        let mapped = format!(
            "0000000000000000{}{}",
            word(0, 0, 0xff, 0xff),
            word(127, 0, 0, 1)
        );
        let server: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let client: SocketAddr = "127.0.0.1:51000".parse().unwrap();
        let text = table(&[(format!("{mapped}:C738"), format!("{mapped}:9C40"), 1002)]);
        assert_eq!(owner_in(&text, client, server), Some(1002));
    }

    /// "Me" is the owner of the server's own end of the connection, never a lookup elsewhere
    /// (review finding N2): the same user is served whatever uid that is, another is not, and
    /// a table missing either end decides nothing.
    #[test]
    fn the_client_is_judged_against_the_servers_own_end() {
        let lo = word(127, 0, 0, 1);
        let server: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let client: SocketAddr = "127.0.0.1:51000".parse().unwrap();
        let rows = |server_uid, client_uid| {
            table(&[
                (format!("{lo}:9C40"), format!("{lo}:C738"), server_uid),
                (format!("{lo}:C738"), format!("{lo}:9C40"), client_uid),
            ])
        };
        assert_eq!(judge(&[rows(1000, 1000)], client, server), Peer::SameUser);
        // Root's own sockets, as a process that is not dumpable would still have its user's.
        assert_eq!(judge(&[rows(0, 0)], client, server), Peer::SameUser);
        assert_eq!(judge(&[rows(1000, 1001)], client, server), Peer::OtherUser);
        // The two ends in different tables (one read per family): still both found.
        let server_only = table(&[(format!("{lo}:9C40"), format!("{lo}:C738"), 1000)]);
        let client_only = table(&[(format!("{lo}:C738"), format!("{lo}:9C40"), 1001)]);
        assert_eq!(
            judge(&[server_only.clone(), client_only.clone()], client, server),
            Peer::OtherUser
        );
        assert_eq!(judge(&[server_only], client, server), Peer::Unknown);
        assert_eq!(judge(&[client_only], client, server), Peer::Unknown);
        assert_eq!(judge::<String>(&[], client, server), Peer::Unknown);
    }

    #[test]
    fn malformed_rows_name_no_owner() {
        let server: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let client: SocketAddr = "127.0.0.1:51000".parse().unwrap();
        for text in [
            "header\n",
            "header\n 0: zz:C738 0100007F:9C40 01 0 0 0 1000\n",
            "header\n 0: 0100007F:C738\n",
            "header\n 0: 0100007F:C738 0100007F:9C40 01 0 0 0 nobody\n",
        ] {
            assert_eq!(owner_in(text, client, server), None, "{text}");
        }
    }

    /// The tables name this process's own connection as this user's, on Linux and on Windows.
    /// Port 0 only.
    #[test]
    fn a_connection_of_this_process_is_this_users() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let expected = if cfg!(any(target_os = "linux", windows)) {
            Peer::SameUser
        } else {
            Peer::Unknown
        };
        assert_eq!(of(&accepted), expected);
    }

    // --- Windows: the table's bytes and the judge, on every system -----------------------------

    /// One `MIB_TCPROW_OWNER_MODULE` byte for byte as Windows stores it on a little-endian
    /// machine, written out by hand rather than by the parser's own rules.
    fn mib_row(local: [u8; 6], remote: [u8; 6], pid: u32, created: i64) -> Vec<u8> {
        mib_row_in(ESTABLISHED, local, remote, pid, created)
    }

    /// `MIB_TCP_STATE_ESTAB`.
    const ESTABLISHED: u32 = 5;

    /// [`mib_row`] in connection state `state`.
    fn mib_row_in(state: u32, local: [u8; 6], remote: [u8; 6], pid: u32, created: i64) -> Vec<u8> {
        let mut row = Vec::with_capacity(ROW_BYTES);
        row.extend_from_slice(&state.to_le_bytes()); // dwState
        for [a, b, c, d, hi, lo] in [local, remote] {
            // dwXxxAddr: an `in_addr`, network order; dwXxxPort: network order in the low 16
            // bits, the high 16 bits left as Windows may leave them (not zeroed).
            row.extend_from_slice(&[a, b, c, d]);
            row.extend_from_slice(&[hi, lo, 0xEE, 0xEE]);
        }
        row.extend_from_slice(&pid.to_le_bytes());
        row.extend_from_slice(&created.to_le_bytes());
        row.resize(ROW_BYTES, 0xAB); // OwningModuleInfo
        row
    }

    fn mib_table(count: u32, rows: &[Vec<u8>]) -> Vec<u8> {
        let mut table = count.to_le_bytes().to_vec();
        table.resize(ROWS_AT, 0);
        for row in rows {
            table.extend_from_slice(row);
        }
        table
    }

    const SERVER: [u8; 6] = [127, 0, 0, 1, 0x9C, 0x40]; // 127.0.0.1:40000
    const CLIENT: [u8; 6] = [127, 0, 0, 1, 0xC7, 0x38]; // 127.0.0.1:51000
    const SOCKET_MADE: i64 = 134_000_000_000_000_000;

    fn ends() -> (SocketAddr, SocketAddr) {
        (
            "127.0.0.1:51000".parse().unwrap(),
            "127.0.0.1:40000".parse().unwrap(),
        )
    }

    #[test]
    fn a_mib_row_is_read_in_windows_byte_order() {
        let table = mib_table(
            1,
            &[mib_row(
                CLIENT,
                [10, 1, 2, 3, 0x01, 0xBB],
                4321,
                SOCKET_MADE,
            )],
        );
        // The bytes as written out above: address 7F 00 00 01, port C7 38 then the junk half.
        assert_eq!(
            &table[ROWS_AT + 4..ROWS_AT + 12],
            &[0x7F, 0, 0, 1, 0xC7, 0x38, 0xEE, 0xEE]
        );
        let found: Vec<Row> = rows(&table).collect();
        assert_eq!(
            found,
            [Row {
                state: ESTABLISHED,
                local: "127.0.0.1:51000".parse().unwrap(),
                remote: "10.1.2.3:443".parse().unwrap(),
                pid: 4321,
                created: SOCKET_MADE,
            }]
        );
    }

    #[test]
    fn only_whole_rows_are_read_whatever_the_count_says() {
        let row = mib_row(CLIENT, SERVER, 77, SOCKET_MADE);
        // The count claims three rows; the bytes hold one and a half.
        let mut table = mib_table(3, std::slice::from_ref(&row));
        table.extend_from_slice(&row[..ROW_BYTES / 2]);
        assert_eq!(rows(&table).count(), 1);
        // A count of zero reads none; a table too short for its header reads none.
        assert_eq!(rows(&mib_table(0, &[row])).count(), 0);
        for short in [&[][..], &[1, 0][..], &[1, 0, 0, 0, 0, 0][..]] {
            assert_eq!(rows(short).count(), 0);
        }
    }

    const ME: &[u8] = &[1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0xE8, 3, 0, 0];
    const SOMEONE: &[u8] = &[1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0xE9, 3, 0, 0];

    /// The judge with a table of the server's own end, the client's end (process `pid`) and an
    /// unrelated connection, and `user_of` standing in for the process lookup.
    fn judged(pid: u32, user_of: Result<(Vec<u8>, i64), Unproven>) -> Peer {
        let table = mib_table(
            3,
            &[
                mib_row(SERVER, CLIENT, 1000, SOCKET_MADE),
                mib_row([127, 0, 0, 1, 0xC7, 0x39], SERVER, 2000, SOCKET_MADE),
                mib_row(CLIENT, SERVER, pid, SOCKET_MADE),
            ],
        );
        let (client, server) = ends();
        judge_windows(&table, client, server, Some(ME), |asked| {
            assert_eq!(asked, pid, "the client's row is the one asked about");
            user_of
        })
    }

    #[test]
    fn on_windows_only_a_client_proven_this_users_is_served() {
        let at_start = SOCKET_MADE - 5_000_000; // the process half a second before its socket
        assert_eq!(judged(4242, Ok((ME.to_vec(), at_start))), Peer::SameUser);
        // Made in the same tick as its socket: still the socket's own process.
        assert_eq!(
            judged(
                4242,
                Ok((ME.to_vec(), SOCKET_MADE + SAME_PROCESS_TOLERANCE))
            ),
            Peer::SameUser
        );
        assert_eq!(
            judged(4242, Ok((SOMEONE.to_vec(), at_start))),
            Peer::OtherUser
        );
        // What another account's process gives a standard user, and an elevated one's token.
        for why in [Unproven::Process, Unproven::Token] {
            assert_eq!(judged(4242, Err(why)), Peer::Unproven(why));
        }
    }

    #[test]
    fn a_reused_process_id_proves_nothing() {
        // The socket's own process has gone, and this user's process got its id after the socket
        // was made: refused, however much the user matches.
        let later = SOCKET_MADE + SAME_PROCESS_TOLERANCE + 1;
        assert_eq!(
            judged(4242, Ok((ME.to_vec(), later))),
            Peer::Unproven(Unproven::Reused)
        );
        // A row without a time cannot show the process is the socket's.
        let table = mib_table(1, &[mib_row(CLIENT, SERVER, 4242, 0)]);
        let (client, server) = ends();
        assert_eq!(
            judge_windows(&table, client, server, Some(ME), |_| Ok((ME.to_vec(), 1))),
            Peer::Unproven(Unproven::Reused)
        );
    }

    #[test]
    fn no_row_a_system_process_or_no_own_user_is_refused() {
        let (client, server) = ends();
        let never =
            |_: u32| -> Result<(Vec<u8>, i64), Unproven> { panic!("no process is looked up") };
        // Only the server's own end and an unrelated connection: no row for the client.
        let table = mib_table(
            2,
            &[
                mib_row(SERVER, CLIENT, 1000, SOCKET_MADE),
                mib_row(CLIENT, [127, 0, 0, 1, 0x9C, 0x41], 4242, SOCKET_MADE),
            ],
        );
        assert_eq!(
            judge_windows(&table, client, server, Some(ME), never),
            Peer::Unproven(Unproven::NoRow)
        );
        assert_eq!(
            judge_windows(&[], client, server, Some(ME), never),
            Peer::Unproven(Unproven::NoRow)
        );
        // An established row held by the idle process (id 0: passed over as naming no live
        // connection, so no row is left) or by the system process (id 4).
        for pid in [0, 4] {
            let table = mib_table(1, &[mib_row(CLIENT, SERVER, pid, SOCKET_MADE)]);
            assert_eq!(
                judge_windows(&table, client, server, Some(ME), never),
                Peer::Unproven(Unproven::System),
                "{pid}"
            );
        }
        // This process's own user unknown: nothing can be proven.
        let table = mib_table(1, &[mib_row(CLIENT, SERVER, 4242, SOCKET_MADE)]);
        assert_eq!(
            judge_windows::<Vec<u8>, [u8]>(&table, client, server, None, never),
            Peer::Unproven(Unproven::Me)
        );
        // An IPv6 end is never in the IPv4 table.
        let v6: SocketAddr = "[::1]:51000".parse().unwrap();
        assert_eq!(
            judge_windows(&table, v6, server, Some(ME), never),
            Peer::Unproven(Unproven::NoRow)
        );
    }

    #[test]
    fn every_reason_is_logged_under_its_own_bit_and_names_nothing() {
        let all = [
            Unproven::Table,
            Unproven::NoRow,
            Unproven::System,
            Unproven::Process,
            Unproven::Token,
            Unproven::Me,
            Unproven::Reused,
            Unproven::Ambiguous,
        ];
        let bits: std::collections::BTreeSet<u16> = all.iter().map(|&why| why as u16).collect();
        assert_eq!(bits.len(), all.len());
        assert!(bits.iter().all(|&bit| bit < 16));
        for why in all {
            assert!(!why.reason().chars().any(|c| c.is_ascii_digit()), "{why:?}");
            let logged = AtomicU16::new(0);
            why.log_once_to(&logged);
            why.log_once_to(&logged);
            assert_eq!(logged.load(Ordering::Relaxed), why.bit(), "{why:?}");
        }
        assert!(Peer::Unproven(Unproven::Process) != Peer::OtherUser);
    }

    /// The log gets one line per reason, however often a client is refused for it (review
    /// finding v5-4): a hostile program connecting in a loop cannot grow the log. The line names
    /// the reason and where the count is, nothing of the client.
    #[test]
    fn a_reason_is_written_once_however_often_it_is_refused() {
        let logged = AtomicU16::new(0);
        let mut lines = Vec::new();
        for _ in 0..1000 {
            Unproven::Process.log_once_in(&logged, |line| lines.push(line.to_owned()));
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            lines[0],
            "browser server: a connection was refused: the client's process could not be opened \
             (logged once; status: speed_mode.browser.unidentified_clients)"
        );
        // Another reason gets its own one line; the first stays written once.
        for why in [Unproven::Token, Unproven::Process, Unproven::Token] {
            why.log_once_in(&logged, |line| lines.push(line.to_owned()));
        }
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[1].contains(Unproven::Token.reason()), "{lines:?}");
        assert_eq!(
            logged.load(Ordering::Relaxed),
            Unproven::Process.bit() | Unproven::Token.bit()
        );
    }

    /// A closed earlier connection of the same ends (`TIME_WAIT`, id 0), listed before the live
    /// row, is passed over (review finding v5-1): the user's own client is still served, and its
    /// process is the one asked about. Rows that name no process prove nothing either way.
    #[test]
    fn a_closed_connection_of_the_same_ends_is_passed_over() {
        let (client, server) = ends();
        let at_start = SOCKET_MADE - 5_000_000;
        let ask = |pid: u32| {
            move |asked: u32| -> Result<(Vec<u8>, i64), Unproven> {
                assert_eq!(asked, pid, "only the live row's process is asked about");
                Ok((ME.to_vec(), at_start))
            }
        };
        let earlier = SOCKET_MADE - 600_000_000; // a minute before
        for dead in [
            mib_row_in(TIME_WAIT, CLIENT, SERVER, 0, earlier),
            // A dead row that still carries an id (not seen on Windows; passed over all the same).
            mib_row_in(TIME_WAIT, CLIENT, SERVER, 999, earlier),
            mib_row_in(DELETE_TCB, CLIENT, SERVER, 999, earlier),
            // An orphaned connection no process holds any more.
            mib_row_in(ESTABLISHED, CLIENT, SERVER, 0, earlier),
        ] {
            let table = mib_table(
                3,
                &[
                    dead.clone(),
                    mib_row(SERVER, CLIENT, 1000, SOCKET_MADE),
                    mib_row(CLIENT, SERVER, 4242, SOCKET_MADE),
                ],
            );
            assert_eq!(
                judge_windows(&table, client, server, Some(ME), ask(4242)),
                Peer::SameUser
            );
            // Another user's live client is still another user's, after the dead row as well.
            let table = mib_table(
                2,
                &[dead.clone(), mib_row(CLIENT, SERVER, 4242, SOCKET_MADE)],
            );
            assert_eq!(
                judge_windows(&table, client, server, Some(ME), |_| Ok((
                    SOMEONE.to_vec(),
                    at_start
                ))),
                Peer::OtherUser
            );
            // The dead row alone names no program: refused, nothing asked.
            let table = mib_table(1, std::slice::from_ref(&dead));
            assert_eq!(
                judge_windows(
                    &table,
                    client,
                    server,
                    Some(ME),
                    |_| -> Result<(Vec<u8>, i64), Unproven> { panic!("no process is looked up") }
                ),
                Peer::Unproven(Unproven::System)
            );
        }
        // The system process holding the live row beside a dead one: refused.
        let table = mib_table(
            2,
            &[
                mib_row_in(TIME_WAIT, CLIENT, SERVER, 0, earlier),
                mib_row(CLIENT, SERVER, 4, SOCKET_MADE),
            ],
        );
        assert_eq!(
            judge_windows(&table, client, server, Some(ME), ask(4)),
            Peer::Unproven(Unproven::System)
        );
    }

    /// Two live rows of the same ends cannot both be the client's: which process holds the
    /// connection is not known, and nothing is asked — whichever of them comes first.
    #[test]
    fn two_live_rows_of_the_same_ends_prove_nothing() {
        let (client, server) = ends();
        let never =
            |_: u32| -> Result<(Vec<u8>, i64), Unproven> { panic!("no process is looked up") };
        for (first, second) in [(4242, 5151), (5151, 4242), (4242, 4242)] {
            let table = mib_table(
                2,
                &[
                    mib_row(CLIENT, SERVER, first, SOCKET_MADE),
                    mib_row(CLIENT, SERVER, second, SOCKET_MADE),
                ],
            );
            assert_eq!(
                judge_windows(&table, client, server, Some(ME), never),
                Peer::Unproven(Unproven::Ambiguous),
                "{first} {second}"
            );
        }
    }

    /// The real table: this process's own connection is found, both its ends, with this
    /// process's id and a creation time on the same clock as the process's — after this process
    /// was made, and not after now. Port 0 only.
    #[cfg(windows)]
    #[test]
    fn the_real_table_names_this_process_and_a_time_on_the_process_clock() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let table = crate::win::peer::tcp_table().expect("the table");
        let (client_at, server_at) = (client.local_addr().unwrap(), accepted.local_addr().unwrap());
        let row = rows(&table)
            .find(|row| {
                SocketAddr::V4(row.local) == client_at && SocketAddr::V4(row.remote) == server_at
            })
            .expect("the client's row");
        assert_eq!(row.pid, std::process::id());
        assert!(
            rows(&table).any(|row| SocketAddr::V4(row.local) == server_at
                && SocketAddr::V4(row.remote) == client_at
                && row.pid == std::process::id()),
            "the server's own end"
        );
        let me = crate::win::peer::process(std::process::id()).expect("this process");
        assert_eq!(Some(me.user.as_slice()), crate::win::peer::own_user());
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                / 100,
        )
        .unwrap()
            + 116_444_736_000_000_000;
        println!(
            "socket made {} ms after the process; now {} ms after the socket",
            (row.created - me.created) / 10_000,
            (now - row.created) / 10_000
        );
        assert!(
            me.created <= row.created + SAME_PROCESS_TOLERANCE,
            "{me_created} {row:?}",
            me_created = me.created
        );
        assert!(row.created <= now + SAME_PROCESS_TOLERANCE, "{now} {row:?}");
    }

    /// Set in the child half of the test below: the port its parent listens on.
    #[cfg(windows)]
    const PEER_CHILD_PORT: &str = "CROSSFX_TEST_PEER_CHILD_PORT";

    /// Another process of this user — this test binary run again — connects to a port-0
    /// listener: the table names the child's id, not this process's, and its user is read as
    /// this user's. The child holds the connection until the parent closes it (20 s at most).
    #[cfg(windows)]
    #[test]
    fn a_child_process_of_this_user_is_found_and_served() {
        use std::io::Read as _;
        use std::time::{Duration, Instant};

        if let Ok(port) = std::env::var(PEER_CHILD_PORT) {
            let port: u16 = port.parse().expect("a port");
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the parent's port");
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let _ = stream.read(&mut [0_u8; 1]);
            println!("peer child ran");
            return;
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_, module) = module_path!()
            .split_once("::")
            .expect("a module of the crate");
        let name = format!("{module}::a_child_process_of_this_user_is_found_and_served");
        let mut command =
            crossfx_core::test_support::command(std::env::current_exe().expect("this test binary"));
        command
            .args([name.as_str(), "--exact", "--test-threads=1", "--nocapture"])
            .env(PEER_CHILD_PORT, port.to_string())
            .stdout(std::process::Stdio::piped());
        let mut child = crossfx_core::test_support::spawn(command).expect("the child starts");
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let accepted = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "the child never connected");
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(err) => panic!("accept: {err}"),
            }
        };
        accepted.set_nonblocking(false).unwrap();
        assert_eq!(of(&accepted), Peer::SameUser);
        let table = crate::win::peer::tcp_table().expect("the table");
        let (client_at, server_at) = (
            accepted.peer_addr().unwrap(),
            accepted.local_addr().unwrap(),
        );
        let row = rows(&table)
            .find(|row| {
                SocketAddr::V4(row.local) == client_at && SocketAddr::V4(row.remote) == server_at
            })
            .expect("the child's row");
        assert_eq!(row.pid, child.id(), "the child's own process, not this one");
        assert_ne!(row.pid, std::process::id());
        let process = crate::win::peer::process(row.pid).expect("the child's process");
        println!(
            "the child's socket was made {} ms after the child",
            (row.created - process.created) / 10_000
        );
        assert!(process.created <= row.created + SAME_PROCESS_TOLERANCE);
        drop(accepted);
        let mut stdout = String::new();
        child
            .take_stdout()
            .expect("piped")
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(child.wait().unwrap().success(), "{stdout}");
        assert!(stdout.contains("peer child ran"), "{stdout}");
    }
}
