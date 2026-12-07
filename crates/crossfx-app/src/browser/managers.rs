//! The userscript managers CrossFX knows, and the one release-time switch for ScriptCat (design
//! §2.1, the owner's answer 9.N2).
//!
//! Tampermonkey and Violentmonkey are always supported. Greasemonkey and every other manager are
//! not: Greasemonkey 4 updates a script from its install URL whatever the metadata says, and an
//! unknown manager may do the same, which over plain HTTP from `127.0.0.1` would let any program
//! holding the port push code (§7.3). ScriptCat honours `@updateURL none` and `@downloadURL none`
//! and is the third official manager: it passed its gate (§8.3, "ScriptCat's gate") in Brave,
//! Microsoft Edge and Firefox Nightly on 2026-12-07.
//!
//! The userscript never reads this: the switch lives in CrossFX alone, so moving it needs no new
//! script revision and no reinstall.

/// Where a manager stands with CrossFX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ManagerStatus {
    /// Supported and recommended, like Tampermonkey and Violentmonkey.
    Official,
    /// Not supported officially, but it should work: the note says so.
    ShouldWork,
    /// Not supported: warned about like any unknown manager, and counted in
    /// `unsupported_handlers`.
    Unsupported,
    /// Not checked yet: behaves in the app exactly as [`ManagerStatus::ShouldWork`]; only the
    /// docs differ ("not checked yet").
    Unchecked,
}

impl ManagerStatus {
    /// The four values, for the tests that walk them.
    pub const ALL: [Self; 4] = [
        Self::Official,
        Self::ShouldWork,
        Self::Unsupported,
        Self::Unchecked,
    ];

    /// The landing page's `data-crossfx-scriptcat` value: `official`, `should_work` or
    /// `unsupported` (`Unchecked` renders `should_work`).
    #[must_use]
    pub const fn page_value(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::ShouldWork | Self::Unchecked => "should_work",
            Self::Unsupported => "unsupported",
        }
    }

    /// Whether every recommendation names ScriptCat beside Tampermonkey and Violentmonkey.
    #[must_use]
    pub const fn recommended(self) -> bool {
        matches!(self, Self::Official)
    }
}

/// ScriptCat's status: `Official`, since ScriptCat 1.5.2 passed the six items of its gate (design
/// §8.3) in Brave, Microsoft Edge and Firefox Nightly on 2026-12-07 (`live-results.md`). The docs
/// have sentences of their own for each status, and `crossfx-app/tests/speed_docs.rs` holds them to
/// this constant: change them together.
pub const SCRIPTCAT_STATUS: ManagerStatus = ManagerStatus::Official;

/// Whether the landing page shows Firefox's one-time permission step for a Manifest V3 manager
/// (ScriptCat): the optional user-scripts permission in `about:addons` (design §5.3). It is needed:
/// in the live check of 2026-12-07 ScriptCat 1.5.2 in Firefox Nightly had to be allowed it once.
pub const FIREFOX_PERMISSION_STEP: bool = true;

/// The handler names the script reports for the three managers CrossFX knows (`GM_info
/// .scriptHandler`, normalised: lower case, spaces as `_`; design §2.1, V2-8).
pub const TAMPERMONKEY: &str = "tampermonkey";
/// See [`TAMPERMONKEY`].
pub const VIOLENTMONKEY: &str = "violentmonkey";
/// See [`TAMPERMONKEY`].
pub const SCRIPTCAT: &str = "scriptcat";

/// Whether frames of the manager `handler` count in `unsupported_handlers`: every name but the
/// three known ones (`other` included), and ScriptCat while its status is
/// [`ManagerStatus::Unsupported`].
#[must_use]
pub fn is_unsupported(handler: &str, scriptcat: ManagerStatus) -> bool {
    match handler {
        TAMPERMONKEY | VIOLENTMONKEY => false,
        SCRIPTCAT => scriptcat == ManagerStatus::Unsupported,
        _ => true,
    }
}

/// The managers every recommendation names, in the interface language: "Tampermonkey or
/// Violentmonkey", or with ScriptCat while it is [`ManagerStatus::Official`]. `tr` is the
/// translation to use (the interface's, or one table's in the tests).
#[must_use]
pub fn recommended(scriptcat: ManagerStatus, tr: &dyn Fn(&str) -> String) -> String {
    if scriptcat.recommended() {
        tr("Tampermonkey, Violentmonkey or ScriptCat")
    } else {
        tr("Tampermonkey or Violentmonkey")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scriptcat_counts_as_unsupported_only_while_its_status_says_so() {
        for status in ManagerStatus::ALL {
            assert!(!is_unsupported(TAMPERMONKEY, status));
            assert!(!is_unsupported(VIOLENTMONKEY, status));
            assert_eq!(
                is_unsupported(SCRIPTCAT, status),
                status == ManagerStatus::Unsupported
            );
            for other in [
                "other",
                "greasemonkey",
                "adguard",
                "firemonkey",
                "userscripts",
            ] {
                assert!(is_unsupported(other, status), "{other}");
            }
        }
    }

    #[test]
    fn scriptcat_is_official_and_every_recommendation_names_it() {
        // Its gate was passed on 2026-12-07 (design §8.3, the owner's answer 9.N2).
        assert_eq!(SCRIPTCAT_STATUS, ManagerStatus::Official);
        assert_eq!(
            recommended(SCRIPTCAT_STATUS, &str::to_owned),
            "Tampermonkey, Violentmonkey or ScriptCat"
        );
    }

    #[test]
    fn unchecked_behaves_as_should_work_and_only_official_is_recommended() {
        assert_eq!(
            ManagerStatus::Unchecked.page_value(),
            ManagerStatus::ShouldWork.page_value()
        );
        assert_eq!(ManagerStatus::Official.page_value(), "official");
        assert_eq!(ManagerStatus::Unsupported.page_value(), "unsupported");
        let english = |key: &str| key.to_owned();
        for status in ManagerStatus::ALL {
            let list = recommended(status, &english);
            assert_eq!(
                list.contains("ScriptCat"),
                status == ManagerStatus::Official
            );
            assert!(list.starts_with("Tampermonkey"));
        }
    }
}
