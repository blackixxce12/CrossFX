//! The compiled-in actionable set (driver design rev 2 §3.2.1; the APO design §4.2, R2 §3.3).
//!
//! What an elevated helper may act on is fixed in its code: the hardware id, the package's file
//! names and hashes, the record's key and value names, the tag's property keys, FxSound's
//! UpgradeCode — crossfx-core's constants (`fxvad`). No caller gives it an INF path, a hardware id,
//! an instance id or a key. Where data a user can write does play a part (an endpoint chosen in the
//! settings, a role's previous default), it only **selects among** what the helper itself found
//! eligible: [`select`] returns one of the helper's own candidates or nothing, never a value built
//! from the user's text.

/// The candidate in `eligible` whose id (`id`) is `wanted`, compared without regard to ASCII case
/// (Windows' device and endpoint ids are case-insensitive); `None` when `wanted` names none of them,
/// is empty, or names more than one (an ambiguous choice selects nothing).
pub fn select<'a, T>(eligible: &'a [T], id: impl Fn(&T) -> &str, wanted: &str) -> Option<&'a T> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    let mut found = eligible
        .iter()
        .filter(|candidate| id(candidate).eq_ignore_ascii_case(wanted));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct Endpoint {
        id: &'static str,
        name: &'static str,
    }

    const FOUND: [Endpoint; 2] = [
        Endpoint {
            id: "{0.0.0.00000000}.{aaaa}",
            name: "Speakers",
        },
        Endpoint {
            id: "{0.0.0.00000000}.{bbbb}",
            name: "Headphones",
        },
    ];

    #[test]
    fn a_choice_selects_one_of_the_helpers_own_candidates() {
        let chosen = select(&FOUND, |e| e.id, "{0.0.0.00000000}.{BBBB}");
        assert_eq!(chosen, Some(&FOUND[1]));
        // The candidate returned is the helper's, not the user's spelling.
        assert_eq!(chosen.map(|e| e.id), Some("{0.0.0.00000000}.{bbbb}"));
    }

    #[test]
    fn anything_else_selects_nothing() {
        for wanted in [
            "",
            "   ",
            "{0.0.0.00000000}.{cccc}",
            r"ROOT\FXVAD",
            r"C:\Users\u\evil.inf",
            "{0.0.0.00000000}.{aaaa}x",
        ] {
            assert_eq!(select(&FOUND, |e| e.id, wanted), None, "{wanted:?}");
        }
        let empty: [Endpoint; 0] = [];
        assert_eq!(select(&empty, |e| e.id, "{0.0.0.00000000}.{aaaa}"), None);
    }

    #[test]
    fn an_ambiguous_choice_selects_nothing() {
        let twice = [
            Endpoint {
                id: "x",
                name: "one",
            },
            Endpoint {
                id: "X",
                name: "two",
            },
        ];
        assert_eq!(select(&twice, |e| e.id, "x"), None);
        assert_eq!(select(&FOUND, |e| e.name, "speakers"), Some(&FOUND[0]));
    }
}
