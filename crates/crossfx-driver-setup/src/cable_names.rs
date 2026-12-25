//! `cable-names`: the names of VB-Audio's virtual cable where Windows changes them for an
//! administrator only (`crossfx_core::cable_names`, `crossfx_policy::cable`), and their return at
//! the uninstall. It has nothing to do with FxSound's driver; it is a verb of this helper because
//! this is the elevated program every installer of CrossFX brings and every uninstall runs.
//!
//! The two endpoint IDs a caller may pass only say which side of a cable is to have a name: the one
//! programs play into, and the one they record from. What is named is found here, among the endpoints this process itself takes to be VB-Audio's, and the names are
//! the compiled-in ones.

use std::time::Duration;

use crossfx_core::cable_names::{Lanes, Outcome, Refusal, Wish};

use crate::exit::Exit;
use crate::os::Os;

/// How long the verb may wait for another run of the helper.
pub const LIMIT: Duration = Duration::from_secs(30);

/// Whether `id` is spelled as an endpoint ID: `{0.0.0.00000000}.{<GUID>}`, 0 to play and 1 to
/// record. Nothing else gets past the command line.
#[must_use]
pub fn is_endpoint_id(id: &str) -> bool {
    id.strip_prefix("{0.0.0.00000000}.")
        .or_else(|| id.strip_prefix("{0.0.1.00000000}."))
        .is_some_and(crate::engine::is_guid)
}

/// Run the verb once `begin_change` has let it: elevated, from CrossFX's folder, alone.
pub fn run(
    os: &mut dyn Os,
    apply: impl FnOnce(&Lanes, Wish) -> Outcome,
    lanes: &Lanes,
    wish: Wish,
) -> (Vec<String>, Exit) {
    if let Err(refused) = os.begin_change(LIMIT) {
        return (
            vec![format!("refused: {refused}")],
            Exit::of_refusal(&refused),
        );
    }
    let outcome = apply(lanes, wish);
    let mut lines: Vec<String> = outcome
        .changes
        .iter()
        .map(|change| format!("{}: {:?} -> {:?}", change.id, change.from, change.to))
        .collect();
    let exit = match &outcome.refused {
        Some(refusal) => {
            lines.push(format!("the names were not all changed: {refusal}"));
            match refusal {
                Refusal::AccessDenied => Exit::Refused,
                _ => Exit::Failed,
            }
        }
        None if outcome.changes.is_empty() => {
            lines.push("no name to change".to_owned());
            Exit::Nothing
        }
        None => Exit::Changed,
    };
    (lines, exit)
}

#[cfg(test)]
mod tests {
    use crossfx_core::cable_names::{Change, What};

    use super::*;

    #[test]
    fn only_an_endpoint_s_id_is_one() {
        assert!(is_endpoint_id(
            "{0.0.0.00000000}.{da28be9b-345d-4dd8-92be-ea1f9fcc7c74}"
        ));
        for id in [
            "",
            "{da28be9b-345d-4dd8-92be-ea1f9fcc7c74}",
            "{0.0.0.00000000}.{da28be9b}",
            "{0.0.0.00000000}.{da28be9b-345d-4dd8-92be-ea1f9fcc7c74}\\x",
            "CABLE Input",
        ] {
            assert!(!is_endpoint_id(id), "{id}");
        }
    }

    #[test]
    fn the_exit_code_says_what_came_of_it() {
        let change = Change {
            id: "x".to_owned(),
            what: What::Name,
            from: "CABLE Input".to_owned(),
            to: "CrossFX Output".to_owned(),
        };
        for (changes, refused, exit) in [
            (vec![change.clone()], None, Exit::Changed),
            (vec![], None, Exit::Nothing),
            (vec![], Some(Refusal::AccessDenied), Exit::Refused),
            (vec![change], Some(Refusal::NotTaken), Exit::Failed),
        ] {
            let mut os = crate::fake::Fake::new();
            let outcome = Outcome { changes, refused };
            let (lines, code) = run(&mut os, |_, _| outcome, &Lanes::default(), Wish::default());
            assert_eq!(code, exit, "{lines:?}");
        }
    }
}
