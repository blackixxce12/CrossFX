//! The APO's item in the `.msi`: what the command line and the wizard's page say of it, and what
//! this run does then. Pure: the entry points in `msi` read and set the properties.
//!
//! Whether this computer can have the APO at all is not known here: `crossfx_apo_setup::offer`
//! says it, the same answer the setup program's page has.

use crossfx_apo_setup::offer::Offer;

/// The package's hidden feature, for `ADDLOCAL` and `REMOVE`. Windows Installer cannot show a
/// feature greyed out, so the box is on a page of its own.
pub const APO_FEATURE: &str = "ApoEffect";
/// The package's main feature: with it removed, everything is.
const MAIN_FEATURE: &str = "CrossFX";

/// What was said of the APO's item, on the command line or on the wizard's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Nothing: the helper decides by itself, as in 1.2.2.
    Auto,
    /// Install it, beside the driver too.
    On,
    /// Leave it out, and remember it.
    Off,
    /// Take the installed one away (a change of an installed CrossFX).
    Remove,
    /// The page could not offer it: nothing is added and nothing remembered.
    Keep,
}

impl Choice {
    const ALL: [Self; 5] = [Self::Auto, Self::On, Self::Off, Self::Remove, Self::Keep];

    /// The word the property between the wizard and the installation holds.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
            Self::Remove => "remove",
            Self::Keep => "keep",
        }
    }

    /// [`Self::word`] read back. The property can be set on the command line, and what comes of it
    /// ends up on the line of a program that runs as LocalSystem: anything else is no word.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.word() == word)
    }

    /// The word for this run. An installed CrossFX (`installed`) that is told to go without the
    /// item has it taken away, as with a cleared driver feature; a first installation and an
    /// upgrade have nothing of their own to take away, and leave it out.
    #[must_use]
    pub const fn in_run(self, installed: bool) -> Self {
        match self {
            Self::Off | Self::Remove if installed => Self::Remove,
            Self::Off | Self::Remove => Self::Off,
            said => said,
        }
    }

    /// The helper's switch, with the space before it.
    #[must_use]
    pub const fn switch(self) -> &'static str {
        match self {
            Self::Auto | Self::Remove => "",
            Self::On => " --apo=on",
            Self::Off => " --apo=off",
            Self::Keep => " --apo=keep",
        }
    }
}

/// The names in a feature list such as `ADDLOCAL`'s.
fn features(list: Option<&str>) -> impl Iterator<Item = &str> {
    list.unwrap_or_default()
        .split([',', ';'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn names(list: Option<&str>, feature: &str) -> bool {
    features(list).any(|name| name.eq_ignore_ascii_case(feature))
}

/// What `ADDLOCAL` and `REMOVE` say, as the command line gave them. Only the feature's own name is
/// a word about it: `ADDLOCAL=ALL` was a common line before there was an item, and still leaves the
/// decision to the helper. `REMOVE` comes last, as in Windows Installer.
#[must_use]
pub fn command_line_choice(addlocal: Option<&str>, remove: Option<&str>) -> Choice {
    if names(remove, APO_FEATURE) {
        Choice::Off
    } else if names(addlocal, APO_FEATURE) {
        Choice::On
    } else {
        Choice::Auto
    }
}

/// The APO's step in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The helper's `register --from-installer`.
    Register,
    /// The helper's `remove --render-only`.
    Remove,
    /// None.
    Nothing,
}

impl Step {
    /// The word the package's conditions compare with.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Remove => "remove",
            Self::Nothing => "nothing",
        }
    }
}

/// The step for `choice` in a run whose `REMOVE` is `remove`. An uninstall has another action. A
/// run that only takes other features away leaves the APO alone, as in 1.2.2, unless it was named.
#[must_use]
pub fn step(choice: Choice, remove: Option<&str>) -> Step {
    if names(remove, "ALL") || names(remove, MAIN_FEATURE) {
        return Step::Nothing;
    }
    let others = features(remove).any(|name| !name.eq_ignore_ascii_case(APO_FEATURE));
    match choice {
        Choice::Remove => Step::Remove,
        Choice::On | Choice::Off => Step::Register,
        Choice::Auto | Choice::Keep if others => Step::Nothing,
        Choice::Auto | Choice::Keep => Step::Register,
    }
}

/// What the feature is to become, `Some(true)` for installed; `None` leaves it to Windows Installer.
/// The feature only records the answer, so it follows it: the wizard's page and `APOCHOICE` do not
/// name the feature. `refused`: the item was asked for and this computer cannot have it.
#[must_use]
pub const fn feature_wanted(choice: Choice, refused: bool) -> Option<bool> {
    match choice {
        Choice::On => Some(!refused),
        Choice::Off | Choice::Remove => Some(false),
        Choice::Auto | Choice::Keep if refused => Some(false),
        Choice::Auto | Choice::Keep => None,
    }
}

/// The page's box, kept in properties between two visits of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Page {
    /// The page has been opened before.
    pub asked: bool,
    /// The box now.
    pub ticked: bool,
    /// The box as the page last came up with it.
    pub shown: bool,
    /// The user or the command line has said something of it; until then it follows the helper's
    /// default and the driver's feature.
    pub touched: bool,
}

/// The page as it comes up. `said` is the command line's word, `offer` the helper's answer (`None`
/// when it found nothing out), `driver_plays` whether CrossFX will play through the driver. Empty
/// wherever the item is refused, whatever ticked it.
#[must_use]
pub fn open_page(page: Page, said: Choice, offer: Option<&Offer>, driver_plays: bool) -> Page {
    let (touched, wanted) = if page.asked {
        (page.touched || page.ticked != page.shown, page.ticked)
    } else {
        (said != Choice::Auto, said == Choice::On)
    };
    let ticked = offer.is_some_and(|offer| {
        offer.refusal.is_none()
            && if touched {
                wanted
            } else {
                offer.ticked(driver_plays)
            }
    });
    Page {
        asked: true,
        ticked,
        shown: ticked,
        touched,
    }
}

/// What the page says when the user leaves it. `offered` is the helper's answer.
#[must_use]
pub const fn page_choice(page: Page, offered: bool) -> Choice {
    if !offered {
        Choice::Keep
    } else if page.ticked {
        Choice::On
    } else if page.touched || page.shown {
        Choice::Off
    } else {
        Choice::Auto
    }
}

/// The line below the box where the item is refused, in the setup program's words (its `Why…`
/// messages); `None` is an answer that did not come.
#[must_use]
pub fn refusal_text(reason: Option<&str>) -> String {
    let why = match reason {
        Some("windows_10") => "it needs Windows 11",
        Some("arm64" | "not_x64") => "this computer's processor is not supported",
        Some("smart_app_control") => {
            "Smart App Control blocks it, because CrossFX has no code signature yet"
        }
        Some("console_sid_missing") => "Windows did not say which user is signed in",
        Some("no_device") => "there is no playback device it can work with",
        _ => "this computer could not be checked",
    };
    format!("Not available: {why}.")
}

/// The line below the box where the item is offered: what an empty box means here.
/// `driver_chosen`: this run installs the driver.
#[must_use]
pub const fn offer_note(offer: &Offer, installed: bool, driver_chosen: bool) -> &'static str {
    match (offer.installed, installed) {
        (true, true) => "It is installed now. Clear the box to remove it.",
        (true, false) => {
            "It is installed already; clearing the box does not remove it. To remove it, use CrossFX's Settings."
        }
        (false, _) if driver_chosen && offer.default_on => {
            "If the driver is chosen but cannot be installed, the effect is installed instead, unless you have cleared this box yourself."
        }
        (false, _) => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(refusal: Option<&'static str>, installed: bool, default_on: bool) -> Offer {
        Offer {
            item: "apo",
            refusal,
            installed,
            default_on,
        }
    }

    #[test]
    fn only_the_items_own_name_is_a_word_about_it() {
        let choice = command_line_choice;
        assert_eq!(choice(None, None), Choice::Auto);
        for line in [
            "",
            "ALL",
            "CrossFX",
            "CrossFX,FxvadDriver",
            "ApoEffectExtra",
        ] {
            assert_eq!(choice(Some(line), None), Choice::Auto, "{line}");
            assert_eq!(choice(None, Some(line)), Choice::Auto, "{line}");
        }
        for line in ["ApoEffect", "CrossFX, apoeffect", "CrossFX;APOEFFECT"] {
            assert_eq!(choice(Some(line), None), Choice::On, "{line}");
            assert_eq!(choice(None, Some(line)), Choice::Off, "{line}");
        }
        assert_eq!(choice(Some("ALL"), Some("ApoEffect")), Choice::Off);
        assert_eq!(choice(Some("ApoEffect"), Some("ApoEffect")), Choice::Off);
    }

    #[test]
    fn a_run_that_says_nothing_registers_as_1_2_2_did() {
        assert_eq!(Choice::Auto.switch(), "");
        assert_eq!(step(Choice::Auto, None), Step::Register);
        // 1.2.2's condition was NOT REMOVE.
        assert_eq!(step(Choice::Auto, Some("FxvadDriver")), Step::Nothing);
        assert_eq!(step(Choice::Keep, Some("FxvadDriver")), Step::Nothing);
        // Our own feature in the list is no other feature's removal.
        assert_eq!(step(Choice::Auto, Some("ApoEffect")), Step::Register);
        assert_eq!(step(Choice::Keep, Some("ApoEffect")), Step::Register);
    }

    #[test]
    fn a_choice_is_carried_out_beside_a_removed_driver_and_never_in_an_uninstall() {
        for remove in [None, Some("FxvadDriver"), Some("ApoEffect,FxvadDriver")] {
            assert_eq!(step(Choice::On, remove), Step::Register);
            assert_eq!(step(Choice::Off, remove), Step::Register);
            assert_eq!(step(Choice::Remove, remove), Step::Remove);
        }
        for choice in Choice::ALL {
            for remove in ["ALL", "all", "CrossFX", "FxvadDriver,ApoEffect,CrossFX"] {
                assert_eq!(step(choice, Some(remove)), Step::Nothing, "{choice:?}");
            }
        }
    }

    #[test]
    fn the_feature_records_the_answer() {
        assert_eq!(feature_wanted(Choice::On, false), Some(true));
        for choice in Choice::ALL {
            assert_eq!(feature_wanted(choice, true), Some(false), "{choice:?}");
        }
        assert_eq!(feature_wanted(Choice::Off, false), Some(false));
        assert_eq!(feature_wanted(Choice::Remove, false), Some(false));
        // ADDLOCAL=ALL and an upgrade's migrated state stay as Windows Installer has them.
        assert_eq!(feature_wanted(Choice::Auto, false), None);
        assert_eq!(feature_wanted(Choice::Keep, false), None);
    }

    #[test]
    fn a_word_that_is_not_ours_never_reaches_the_helpers_line() {
        for choice in Choice::ALL {
            assert_eq!(Choice::from_word(choice.word()), Some(choice));
        }
        for bad in ["", "ON", "on ", "1", "on --restart-audio", "\" & calc"] {
            assert_eq!(Choice::from_word(bad), None, "{bad:?}");
        }
    }

    /// The helper takes every line the package can build of these switches.
    #[test]
    fn the_helper_takes_the_switches() {
        use crossfx_apo_setup::cli::{Command, ItemChoice, parse};
        for (choice, wanted) in [
            (Choice::Auto, ItemChoice::Auto),
            (Choice::On, ItemChoice::On),
            (Choice::Off, ItemChoice::Off),
            (Choice::Keep, ItemChoice::Keep),
        ] {
            let line = format!(
                "register --from-installer --run-start=1 --record-id {{11111111-1111-4111-8111-111111111111}}{}",
                choice.switch()
            );
            let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            match parse(&args) {
                Ok(Command::Register { apo, .. }) => assert_eq!(apo, wanted),
                other => panic!("{line}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_untouched_box_follows_the_default_and_the_driver() {
        let able = offer(None, false, true);
        let first = open_page(Page::default(), Choice::Auto, Some(&able), true);
        assert!(!first.ticked && !first.touched);
        assert_eq!(page_choice(first, true), Choice::Auto);
        // Back, the driver cleared: ticked by itself; and chosen again: empty again.
        let second = open_page(first, Choice::Auto, Some(&able), false);
        assert!(second.ticked && !second.touched);
        assert_eq!(page_choice(second, true), Choice::On);
        assert!(!open_page(second, Choice::Auto, Some(&able), true).ticked);
        // Removed by the user before: empty, and nothing said.
        let removed = offer(None, false, false);
        let page = open_page(Page::default(), Choice::Auto, Some(&removed), false);
        assert_eq!(page_choice(page, true), Choice::Auto);
        // Installed: ticked beside the driver too.
        let installed = offer(None, true, true);
        assert!(open_page(Page::default(), Choice::Auto, Some(&installed), true).ticked);
    }

    #[test]
    fn the_users_box_stays_as_they_left_it() {
        let able = offer(None, false, true);
        let mut page = open_page(Page::default(), Choice::Auto, Some(&able), true);
        page.ticked = true;
        assert_eq!(page_choice(page, true), Choice::On);
        let again = open_page(page, Choice::Auto, Some(&able), true);
        assert!(again.ticked && again.touched);

        let mut page = open_page(Page::default(), Choice::Auto, Some(&able), false);
        page.ticked = false;
        assert_eq!(page_choice(page, true), Choice::Off);
        let again = open_page(page, Choice::Auto, Some(&able), false);
        assert!(!again.ticked && again.touched);
        assert_eq!(page_choice(again, true), Choice::Off);

        // The command line's word is the user's.
        let page = open_page(Page::default(), Choice::Off, Some(&able), false);
        assert!(!page.ticked);
        assert_eq!(page_choice(page, true), Choice::Off);
        assert!(open_page(Page::default(), Choice::On, Some(&able), true).ticked);
    }

    #[test]
    fn an_empty_box_removes_only_when_an_installed_crossfx_is_changed() {
        let installed = offer(None, true, true);
        let mut page = open_page(Page::default(), Choice::Auto, Some(&installed), false);
        page.ticked = false;
        let said = page_choice(page, true);
        assert_eq!(said.in_run(true), Choice::Remove);
        assert_eq!(said.in_run(false), Choice::Off);
        // APOCHOICE may be typed: no word removes anything in a first installation.
        assert_eq!(Choice::Remove.in_run(false), Choice::Off);
        for other in [Choice::Auto, Choice::On, Choice::Keep] {
            assert_eq!(other.in_run(true), other);
            assert_eq!(other.in_run(false), other);
        }
    }

    #[test]
    fn a_refused_item_is_never_ticked_and_nothing_is_remembered() {
        let refused = offer(Some("windows_10"), false, false);
        for said in Choice::ALL {
            for before in [
                Page::default(),
                Page {
                    asked: true,
                    ticked: true,
                    shown: false,
                    touched: true,
                },
            ] {
                for answer in [Some(&refused), None] {
                    let page = open_page(before, said, answer, false);
                    assert!(!page.ticked, "{said:?}");
                    assert_eq!(page_choice(page, false), Choice::Keep);
                }
            }
        }
    }

    #[test]
    fn the_reasons_are_in_the_setup_programs_words() {
        let iss = include_str!("../../../packaging/windows/crossfx.iss");
        let english = |key: &str| {
            iss.lines()
                .find_map(|line| line.strip_prefix(&format!("english.{key}=")))
                .unwrap_or_else(|| panic!("no {key}"))
        };
        for (reason, key) in [
            ("windows_10", "WhyWindows11"),
            ("arm64", "WhyProcessor"),
            ("not_x64", "WhyProcessor"),
            ("smart_app_control", "WhySmartAppControl"),
            ("console_sid_missing", "WhyNoUser"),
            ("no_device", "WhyNoDevice"),
        ] {
            assert_eq!(
                refusal_text(Some(reason)),
                format!("Not available: {}.", english(key))
            );
        }
        let unknown = refusal_text(None);
        assert!(unknown.contains("could not be checked"));
        assert_eq!(refusal_text(Some("something new")), unknown);
        // The page says it too where the DLL did not run at all.
        assert!(include_str!("../../../packaging/windows/crossfx.wxs").contains(&unknown));
    }

    #[test]
    fn the_note_says_what_an_empty_box_means() {
        let note = offer_note;
        assert!(note(&offer(None, true, true), true, true).contains("Clear the box to remove"));
        assert!(note(&offer(None, true, true), false, true).contains("does not remove"));
        assert!(note(&offer(None, false, true), false, true).contains("cannot be installed"));
        assert_eq!(note(&offer(None, false, true), false, false), "");
        assert_eq!(note(&offer(None, false, false), false, true), "");
    }
}
