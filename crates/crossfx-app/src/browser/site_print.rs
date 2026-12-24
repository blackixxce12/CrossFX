//! The fingerprint of a site's name (1.3.0, R-6): how a frame asks for its site's rule without
//! CrossFX hearing of any site that has none, and without the page hearing of the rules.
//!
//! While there are rules, the script sends SipHash-2-4 of its site's name, keyed with the proof
//! `S`, and of the shorter names a rule may stand under
//! ([`crossfx_core::site_rules::site_tails`]): at most four, the most exact first, each as sixteen
//! lower-case hex digits. A query value holds 32 characters, so the first two are in `u` and the
//! others in `y`. CrossFX compares them with the fingerprints of its own rules, and learns only
//! whether one of them is among these. A program that holds CrossFX's port without knowing `S`
//! cannot try names out against what it is sent.
//!
//! The script has its own copy of the algorithm; the official test vectors hold both.

use super::http::Request;

/// The most names a frame sends.
const MAX_PRINTS: usize = 4;
/// The hex digits of one fingerprint, and the most of them one parameter holds.
const DIGITS: usize = 16;
const MAX_DIGITS: usize = 2 * DIGITS;

/// The fingerprints' key: the proof `S`, as the two halves SipHash takes. No `Debug`: it is a
/// secret.
#[derive(Clone, Copy)]
pub(super) struct PrintKey {
    k0: u64,
    k1: u64,
}

impl PrintKey {
    /// The key of `proof`, 32 hex digits standing for 16 bytes; `None` for anything else.
    pub(super) fn new(proof: &str) -> Option<Self> {
        if proof.len() != MAX_DIGITS || !proof.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let whole = u128::from_str_radix(proof, 16).ok()?;
        Some(Self::from_bytes(whole.to_be_bytes()))
    }

    fn from_bytes(bytes: [u8; 16]) -> Self {
        // The first eight bytes are the low half of the number read little-endian.
        let whole = u128::from_le_bytes(bytes);
        #[allow(clippy::cast_possible_truncation)] // each half is taken on purpose
        Self {
            k0: whole as u64,
            k1: (whole >> 64) as u64,
        }
    }

    /// The fingerprint of `site`, a name as `location.hostname` has it.
    pub(super) fn print(self, site: &str) -> u64 {
        self.hash(site.as_bytes())
    }

    /// SipHash-2-4 of `message`.
    fn hash(self, message: &[u8]) -> u64 {
        let mut state = [
            self.k0 ^ 0x736f_6d65_7073_6575,
            self.k1 ^ 0x646f_7261_6e64_6f6d,
            self.k0 ^ 0x6c79_6765_6e65_7261,
            self.k1 ^ 0x7465_6462_7974_6573,
        ];
        let mut absorb = |word: u64| {
            state[3] ^= word;
            rounds(&mut state, 2);
            state[0] ^= word;
        };
        let chunks = message.chunks_exact(8);
        // The last word: what is left of the message, and its length modulo 256 on top.
        let mut last = [0_u8; 8];
        let rest = chunks.remainder();
        last[..rest.len()].copy_from_slice(rest);
        last[7] = message.len().to_le_bytes()[0];
        for chunk in chunks {
            let mut word = [0_u8; 8];
            word.copy_from_slice(chunk);
            absorb(u64::from_le_bytes(word));
        }
        absorb(u64::from_le_bytes(last));
        state[2] ^= 0xff;
        rounds(&mut state, 4);
        state[0] ^ state[1] ^ state[2] ^ state[3]
    }
}

/// `count` rounds of SipHash's permutation.
const fn rounds(state: &mut [u64; 4], count: usize) {
    let [mut v0, mut v1, mut v2, mut v3] = *state;
    let mut done = 0;
    while done < count {
        v0 = v0.wrapping_add(v1);
        v1 = v1.rotate_left(13) ^ v0;
        v0 = v0.rotate_left(32);
        v2 = v2.wrapping_add(v3);
        v3 = v3.rotate_left(16) ^ v2;
        v0 = v0.wrapping_add(v3);
        v3 = v3.rotate_left(21) ^ v0;
        v2 = v2.wrapping_add(v1);
        v1 = v1.rotate_left(17) ^ v2;
        v2 = v2.rotate_left(32);
        done += 1;
    }
    *state = [v0, v1, v2, v3];
}

/// The fingerprints `request` carries, the most exact name's first. None when there is none, or
/// when anything in them is not as the script writes it: the frame then has the common state, as
/// a site without a rule has.
pub(super) fn sent(request: &Request) -> Vec<u64> {
    let digits = |name| request.param(name).unwrap_or_default();
    let (first, others) = (digits("u"), digits("y"));
    if first.is_empty() {
        return Vec::new();
    }
    let mut prints = Vec::with_capacity(MAX_PRINTS);
    for part in [first, others] {
        let well_formed = part.len() <= MAX_DIGITS
            && part.len().is_multiple_of(DIGITS)
            && part
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !well_formed {
            return Vec::new();
        }
        // The bytes are ASCII, so every cut is between two characters.
        prints.extend(
            (0..part.len())
                .step_by(DIGITS)
                .filter_map(|at| u64::from_str_radix(&part[at..at + DIGITS], 16).ok()),
        );
    }
    prints
}

/// Which of `rules` the most exact of `prints` that is any's is; the first of equal ones. Every
/// pair is compared whatever was found before, so that the time says nothing of the match.
pub(super) fn matching(prints: &[u64], rules: &[u64]) -> Option<usize> {
    let mut found = None;
    for print in prints.iter().rev() {
        for (at, rule) in rules.iter().enumerate().rev() {
            if print == rule {
                found = Some(at);
            }
        }
    }
    found
}

/// What the script sends for a frame of `host`, as query parameters: for the tests.
#[cfg(test)]
pub(crate) fn query(proof: &str, host: &str) -> String {
    let key = PrintKey::new(proof).expect("a proof");
    let prints: Vec<String> = crossfx_core::site_rules::site_tails(host)
        .map(|name| format!("{:016x}", key.print(name)))
        .collect();
    let (first, others) = prints.split_at(prints.len().min(2));
    let mut query = format!("&u={}", first.concat());
    if !others.is_empty() {
        query.push_str(&format!("&y={}", others.concat()));
    }
    query
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::http;

    /// The key of the official vectors, `00 01 … 0f`, as a proof is written.
    const PROOF: &str = "000102030405060708090a0b0c0d0e0f";

    fn key() -> PrintKey {
        PrintKey::new(PROOF).expect("a proof")
    }

    #[test]
    fn the_official_vectors_of_siphash_2_4_hold() {
        // `vectors_sip64` of the reference implementation: the message is `00 01 02 …`, and the
        // value there is the eight bytes little-endian.
        let message: Vec<u8> = (0..15).collect();
        for (length, expected) in [
            (0, 0x726f_db47_dd0e_0e31_u64),
            (1, 0x74f8_39c5_93dc_67fd),
            (7, 0xab02_00f5_8b01_d137),
            (8, 0x93f5_f579_9a93_2462),
            (15, 0xa129_ca61_49be_45e5),
        ] {
            assert_eq!(key().hash(&message[..length]), expected, "{length} bytes");
        }
    }

    #[test]
    fn only_a_proof_makes_a_key() {
        for bad in [
            "",
            "00",
            "000102030405060708090a0b0c0d0e0",
            "+00102030405060708090a0b0c0d0e0f",
        ] {
            assert!(PrintKey::new(bad).is_none(), "{bad}");
        }
        let mut longer = PROOF.to_owned();
        longer.push('0');
        assert!(PrintKey::new(&longer).is_none());
        assert_ne!(
            PrintKey::new("100102030405060708090a0b0c0d0e0f")
                .expect("a proof")
                .print("a.example"),
            key().print("a.example"),
            "another key, another fingerprint"
        );
    }

    fn sent_by(query: &str) -> Vec<u64> {
        let head = format!("GET /v1/state?c=f{query} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n");
        sent(&http::parse(head.as_bytes()).expect("a request the server takes"))
    }

    #[test]
    fn the_fingerprints_are_read_in_order_and_anything_else_is_none() {
        let (a, b) = ("00000000000000a1", "00000000000000b2");
        assert_eq!(sent_by(&format!("&u={a}")), [0xa1]);
        assert_eq!(sent_by(&format!("&u={a}{b}")), [0xa1, 0xb2]);
        assert_eq!(sent_by(&format!("&u={a}{b}&y=")), [0xa1, 0xb2]);
        assert_eq!(sent_by(&format!("&u={a}{b}&y={b}")), [0xa1, 0xb2, 0xb2]);
        assert_eq!(
            sent_by(&format!("&y={b}{a}&u={a}{b}")),
            [0xa1, 0xb2, 0xb2, 0xa1]
        );
        for bad in [
            String::new(),
            "&u=".to_owned(),
            "&u=0".to_owned(),
            format!("&u={}", &a[1..]),
            format!("&u={a}0"),
            "&u=00000000000000A1".to_owned(),
            "&u=000000000000.0a1".to_owned(),
            "&u=youtube.com-----".to_owned(),
            format!("&y={a}"),
            // One bad half spoils the whole: what is left could name a less exact rule.
            format!("&u={a}{b}&y=zz"),
            format!("&u=zz&y={a}"),
        ] {
            assert!(sent_by(&bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn the_most_exact_name_wins_whatever_the_order_of_the_rules() {
        let (exact, wide) = (10, 20);
        assert_eq!(matching(&[exact, wide], &[wide, 5, exact]), Some(2));
        assert_eq!(matching(&[7, wide], &[wide, 5, exact]), Some(0));
        assert_eq!(matching(&[exact], &[exact, exact]), Some(0), "the first");
        assert_eq!(matching(&[7, 8], &[wide, 5, exact]), None);
        assert_eq!(matching(&[], &[wide]), None);
        assert_eq!(matching(&[exact], &[]), None);
    }

    #[test]
    fn a_frame_sends_at_most_four_names_the_whole_one_first() {
        for (host, digits) in [
            ("a.example", (16, 0)),
            ("a.b.example", (32, 0)),
            ("a.b.c.example", (32, 16)),
            ("a.b.c.d.example", (32, 32)),
            ("a.b.c.d.e.f.example", (32, 32)),
        ] {
            let query = query(PROOF, host);
            let prints = sent_by(&query);
            assert_eq!(prints.len() * DIGITS, digits.0 + digits.1, "{host}");
            assert_eq!(query.contains("&y="), digits.1 > 0, "{host}");
            assert_eq!(prints.first(), Some(&key().print(host)));
            assert_eq!(prints.last().copied(), {
                let two = host.rsplitn(3, '.').take(2).collect::<Vec<_>>();
                Some(key().print(&format!("{}.{}", two[1], two[0])))
            });
        }
    }
}
