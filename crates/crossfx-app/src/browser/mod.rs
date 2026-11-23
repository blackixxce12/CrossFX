//! The browser side of the speed modes (item 3.10, `speed-modes/design.md` §2.2): the loopback
//! server the userscript polls, and the secrets it shares with it.
//!
//! The speed modes change each player's `playbackRate` in the browser, through a userscript the
//! user installs once in Tampermonkey, Violentmonkey or ScriptCat. The script asks CrossFX for the
//! mode over HTTP on `127.0.0.1`, on one of four fixed ports ([`PORT_CANDIDATES`]).
//!
//! What is here so far:
//!
//! - [`secrets`]: `browser.toml`, the script's key, proof and event token, generated together and
//!   kept out of every URL, status, log and page.
//!
//! The server itself (`http`, `api`, `script`, `page`, `managers`) arrives with WP2.

pub mod secrets;

/// The ports the server tries, and the scripts search, in order: IANA-unassigned, below both
/// ephemeral ranges, and in different thousands, so that one excluded range of Hyper-V cannot
/// cover them all (design §2.2; the owner's answer 9.13). The port CrossFX last listened on for a
/// whole run ([`secrets::BrowserFile::last_port`]) comes first ([`port_order`]).
///
/// Tests never bind these: a CrossFX may be running on the machine (design §8.1).
pub const PORT_CANDIDATES: [u16; 4] = [27463, 21463, 23463, 25463];

/// The ports in the order the server tries them and a new script searches them: `last_port`
/// first when it is one of [`PORT_CANDIDATES`], then the others in their own order, each once.
#[must_use]
pub fn port_order(last_port: Option<u16>) -> Vec<u16> {
    let mut order = Vec::with_capacity(PORT_CANDIDATES.len());
    if let Some(port) = last_port.filter(|port| PORT_CANDIDATES.contains(port)) {
        order.push(port);
    }
    for port in PORT_CANDIDATES {
        if !order.contains(&port) {
            order.push(port);
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_port_leads_and_every_candidate_comes_once() {
        assert_eq!(port_order(None), [27463, 21463, 23463, 25463]);
        assert_eq!(port_order(Some(27463)), [27463, 21463, 23463, 25463]);
        assert_eq!(port_order(Some(23463)), [23463, 27463, 21463, 25463]);
        assert_eq!(port_order(Some(25463)), [25463, 27463, 21463, 23463]);
        // A port that is not a candidate is ignored: the scripts would never search it.
        assert_eq!(port_order(Some(8080)), [27463, 21463, 23463, 25463]);
        assert_eq!(port_order(Some(0)), [27463, 21463, 23463, 25463]);
    }
}
