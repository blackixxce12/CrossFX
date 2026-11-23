//! Who is on the other end of a loopback connection (review findings pa1, pa2 and pc1 of wave
//! B1): another OS user's program shares `127.0.0.1` with this user's browser, and must never get
//! an answer — not the proof `S` behind a `K` it learned by squatting a candidate port, and not
//! the filled script under a live install nonce it read from a launched browser's command line.
//!
//! - **Linux:** the kernel's socket tables (`/proc/net/tcp`, `/proc/net/tcp6`) name the owner of
//!   every socket of this network namespace, the client's included; a connection from another
//!   user is dropped unanswered. Reading them needs no privilege.
//! - **Windows:** not checked here: the connecting process is found only through the TCP table's
//!   process id, and reading its user needs a handle a sandboxed browser process may refuse,
//!   which would cut off the user's own browser (an owner decision, `fix-1.md`).
//!
//! Anything the tables do not answer — unreadable, or no row for the connection — is let through:
//! another user's socket on this loopback is always in them, so only a fault of this check could
//! give that, and the check must never be what stops the user's own browser.

use std::net::TcpStream;

/// What the check found for one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// The client's socket belongs to this process's user.
    SameUser,
    /// It belongs to another user: no answer.
    OtherUser,
    /// Not known (not Linux, or the tables did not say): served.
    Unknown,
}

/// Who is on the other end of `stream`, an accepted loopback connection.
#[must_use]
pub fn of(stream: &TcpStream) -> Peer {
    #[cfg(target_os = "linux")]
    {
        linux::of(stream)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        Peer::Unknown
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::net::TcpStream;
    use std::os::unix::fs::MetadataExt;

    use super::{Peer, owner_in};

    pub fn of(stream: &TcpStream) -> Peer {
        let (Ok(server), Ok(client)) = (stream.local_addr(), stream.peer_addr()) else {
            return Peer::Unknown;
        };
        // `/proc/self` belongs to this process's effective user.
        let Ok(me) = std::fs::metadata("/proc/self").map(|meta| meta.uid()) else {
            return Peer::Unknown;
        };
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(table) else {
                continue;
            };
            if let Some(owner) = owner_in(&text, client, server) {
                return if owner == me {
                    Peer::SameUser
                } else {
                    Peer::OtherUser
                };
            }
        }
        log::debug!("browser server: no socket table names the client {client}");
        Peer::Unknown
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

    /// The tables name this process's own connection as this user's (Linux only: elsewhere the
    /// check says nothing). Port 0 only.
    #[test]
    fn a_connection_of_this_process_is_this_users() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let expected = if cfg!(target_os = "linux") {
            Peer::SameUser
        } else {
            Peer::Unknown
        };
        assert_eq!(of(&accepted), expected);
    }
}
