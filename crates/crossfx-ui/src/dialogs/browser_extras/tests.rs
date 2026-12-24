use super::super::settings::{
    BrowserLayout, NavIcons, SettingsDialog, SettingsTab, WINDOW_SIZE, browser_body_rect,
    browser_column_width, browser_items, browser_items_with, browser_layout, pane_rect,
};
use super::*;
use crate::state::{ADDITIONS_SCRIPT_REV, BrowserSummary};
use crossfx_core::{Platform, SiteRule, ThemeMode, WindowsParity};
use egui::{Event, PointerButton, Pos2, RawInput};

fn english(key: &str) -> String {
    key.to_owned()
}

fn context() -> Context {
    let ctx = Context::default();
    ctx.set_fonts(crate::theme::font_definitions());
    ctx.all_styles_mut(|style| {
        style.animation_time = 0.0;
        style.scroll_animation = egui::style::ScrollAnimation::none();
    });
    ctx
}

/// The tab with a script of `revision` polling.
fn state(revision: u32) -> SettingsState {
    SettingsState {
        tab: SettingsTab::Browser,
        platform: Platform::WINDOWS,
        browser: BrowserSummary {
            listening: true,
            frames: 1,
            script: ADDITIONS_SCRIPT_REV,
            oldest_script: Some(revision),
            script_seen: revision,
            ..BrowserSummary::default()
        },
        ..SettingsState::default()
    }
}

fn rule(site: &str, mode: SpeedMode, rate: Option<f64>) -> SiteRule {
    SiteRule::new(&normalise_site(site).expect("a site"), mode, rate)
}

fn with_rules(rules: impl IntoIterator<Item = SiteRule>) -> SettingsState {
    let mut state = state(ADDITIONS_SCRIPT_REV);
    for rule in rules {
        state.settings.speed_site_rules.add(rule).expect("added");
    }
    state
}

fn texts(items: &[BrowserItem]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            BrowserItem::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn lines(parts: &[CardPart]) -> Vec<&str> {
    parts
        .iter()
        .filter_map(|part| match part {
            CardPart::Line(line, _) => Some(line.as_str()),
            _ => None,
        })
        .collect()
}

fn rule_parts(state: &SettingsState, index: usize) -> Vec<CardPart> {
    browser_items(&english, state)
        .into_iter()
        .find_map(|item| match item {
            BrowserItem::Extra(ExtraItem::Rule(at, parts)) if at == index => Some(parts),
            _ => None,
        })
        .expect("the rule's card")
}

/// Settings ▸ Browser, drawn in a window, its state between two frames kept.
struct Window {
    ctx: Context,
    assets: AssetCache,
    icons: NavIcons,
    theme: ThemeMode,
}

impl Window {
    fn new() -> Self {
        Self {
            ctx: context(),
            assets: AssetCache::new(),
            icons: NavIcons::new(),
            theme: ThemeMode::Dark,
        }
    }

    fn frame(&mut self, state: &SettingsState, events: Vec<Event>) -> Vec<SettingsAction> {
        self.painted(state, events).0
    }

    fn painted(
        &mut self,
        state: &SettingsState,
        events: Vec<Event>,
    ) -> (Vec<SettingsAction>, Vec<egui::epaint::ClippedShape>) {
        let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
        let mut actions = Vec::new();
        let input = RawInput {
            screen_rect: Some(outer),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            actions = SettingsDialog::new(state)
                .show(
                    ui,
                    outer,
                    Palette::new(self.theme),
                    &mut self.assets,
                    &mut self.icons,
                )
                .actions;
        });
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        (actions, shapes)
    }

    fn body() -> Rect {
        let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
        browser_body_rect(pane_rect(super::super::content_rect(outer)))
    }

    fn editing(&self) -> Editing {
        Editing::load(&self.ctx)
    }

    /// The column laid out unscrolled.
    fn layout(&self, state: &SettingsState) -> BrowserLayout {
        let body = Self::body();
        let mut layout = None;
        let editing = self.editing();
        // In a context of its own: measuring is no frame of the window.
        context()
            .run_ui(RawInput::default(), |ui| {
                layout = Some(browser_layout(
                    ui.ctx(),
                    &english,
                    state,
                    browser_items_with(&english, state, &editing),
                    body.min,
                    browser_column_width(body),
                ));
            })
            .drop_without_applying_deltas();
        layout.expect("laid out")
    }

    /// Where `wanted` stands now, the column turned so that its middle is in sight.
    fn bring(&mut self, state: &SettingsState, wanted: impl Fn(&ExtraItem) -> bool) -> Rect {
        let body = Self::body();
        let layout = self.layout(state);
        let at = layout
            .items
            .iter()
            .find_map(|(item, rect)| match item {
                BrowserItem::Extra(extra) if wanted(extra) => Some(*rect),
                _ => None,
            })
            .expect("the item is in the column");
        let last = (layout.height - body.height()).max(0.0);
        let turn = (at.center().y - body.center().y).clamp(0.0, last);
        for delta in [100_000.0, -turn] {
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, delta),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::default(),
            };
            self.frame(state, vec![Event::PointerMoved(body.center())]);
            self.frame(state, vec![Event::PointerMoved(body.center()), wheel]);
            for _ in 0..40 {
                self.frame(state, Vec::new());
            }
        }
        at.translate(vec2(0.0, -turn))
    }

    /// The button drawn at `at`, whatever its id is made of.
    fn button_at(&self, at: Pos2) -> Id {
        self.ctx.viewport(|viewport| {
            let widgets = &viewport.prev_pass.widgets;
            let mut all = widgets.layers().flat_map(|(_, widgets)| widgets);
            all.find(|widget| widget.sense == Sense::click() && widget.rect.contains(at))
                .expect("a button there")
                .id
        })
    }

    fn click(&mut self, state: &SettingsState, at: Pos2) -> Vec<SettingsAction> {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let mut actions = Vec::new();
        for events in [
            vec![Event::PointerMoved(at)],
            vec![Event::PointerMoved(at), button(true)],
            vec![button(false)],
        ] {
            actions.extend(self.frame(state, events));
        }
        actions
    }

    fn press(&mut self, state: &SettingsState, event: Event) -> Vec<SettingsAction> {
        let mut actions = self.frame(state, vec![event.clone()]);
        if let Event::Key {
            key,
            physical_key,
            modifiers,
            ..
        } = event
        {
            actions.extend(self.frame(
                state,
                vec![Event::Key {
                    key,
                    physical_key,
                    pressed: false,
                    repeat: false,
                    modifiers,
                }],
            ));
        }
        actions
    }
}

fn key(key: Key, modifiers: egui::Modifiers) -> Event {
    placed_key(key, Some(key), modifiers)
}

fn placed_key(key: Key, physical_key: Option<Key>, modifiers: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn tick(row: Rect) -> Pos2 {
    pos2(row.left() + 8.0, row.center().y)
}

/// The rectangle of the first `part` of the card in `rect`.
fn part_rect(rect: Rect, parts: &[CardPart], part: &CardPart) -> Rect {
    let mut at = None;
    context()
        .run_ui(RawInput::default(), |ui| {
            let (rows, _) = card_layout(ui.ctx(), &english, parts, rect.min, rect.width());
            at = parts
                .iter()
                .zip(rows)
                .find(|(other, _)| *other == part)
                .map(|(_, row)| row);
        })
        .drop_without_applying_deltas();
    at.expect("the card has the part")
}

#[test]
fn everything_is_off_and_empty_at_first_and_nothing_asks_for_a_newer_script() {
    // An old script polls: only what is turned on says that it needs another.
    let state = state(ADDITIONS_SCRIPT_REV - 1);
    let settings = &state.settings;
    assert!(!settings.speed_wide_range && !settings.speed_keep_pitch);
    assert!(
        REVERB_ALSO_MODES
            .iter()
            .all(|&m| !settings.mode_has_reverb(m))
    );
    assert!(settings.speed_site_rules.is_empty() && !settings.page_tools.is_active());
    let items = browser_items(&english, &state);
    let lines = texts(&items);
    for absent in [
        WIDE_RANGE_NEEDS_SCRIPT,
        REVERB_NEEDS_SCRIPT,
        SITES_NEED_SCRIPT,
        TOOLS_NEED_SCRIPT,
        POWER_OFF,
        KEY_RULE,
    ] {
        assert!(!lines.contains(&absent), "{absent}");
    }
    assert!(items.contains(&BrowserItem::Extra(ExtraItem::AddSite)));
    assert!(lines.contains(&SITES_PRIVACY) && lines.contains(&PAGE_BADGE_PRIVACY));
}

#[test]
fn what_needs_the_newer_script_says_so_while_an_older_one_polls_above_the_update_button() {
    let mut state = state(ADDITIONS_SCRIPT_REV - 1);
    state.settings.speed_wide_range = true;
    state.settings.speed_reverb_in_normal = true;
    state.settings.page_tools.set_badge(true);
    state
        .settings
        .speed_site_rules
        .add(rule("youtube.com", SpeedMode::Original, None))
        .expect("added");
    let needs = [
        WIDE_RANGE_NEEDS_SCRIPT,
        REVERB_NEEDS_SCRIPT,
        SITES_NEED_SCRIPT,
        TOOLS_NEED_SCRIPT,
    ];
    let items = browser_items(&english, &state);
    let place = |wanted: &str| {
        items
            .iter()
            .position(|item| matches!(item, BrowserItem::Text { text, .. } if text == wanted))
    };
    let buttons = items
        .iter()
        .position(|item| *item == BrowserItem::Buttons)
        .expect("the buttons");
    for line in needs {
        assert!(place(line).expect(line) < buttons, "{line}: «below»");
    }
    // With the script that has them, none of it.
    state.browser.oldest_script = Some(ADDITIONS_SCRIPT_REV);
    let items = browser_items(&english, &state);
    assert!(needs.iter().all(|line| !texts(&items).contains(line)));
    // A script that does not answer has its buttons at the top, where «below» would be wrong.
    state.browser.oldest_script = Some(ADDITIONS_SCRIPT_REV - 1);
    state.browser.script_silent = true;
    let items = browser_items(&english, &state);
    assert!(needs.iter().all(|line| !texts(&items).contains(line)));
}

#[test]
fn the_reverb_and_the_site_rules_say_that_live_streams_are_left_alone() {
    let state = state(ADDITIONS_SCRIPT_REV);
    let items = browser_items(&english, &state);
    let lines = texts(&items);
    let from = |caption: &str| {
        let at = lines.iter().position(|line| *line == caption);
        at.expect("the caption")
    };
    // The reverb's switches stand above the sites, and the sites above the keys.
    let (reverb, sites, keys) = (from(REVERB_ALSO_IN), from(SITES), from(PAGE_KEYS));
    for group in [&lines[reverb..sites], &lines[sites..keys]] {
        assert!(
            group
                .iter()
                .any(|line| line.to_lowercase().contains("live streams")),
            "{group:?}"
        );
    }
}

#[test]
fn hidden_modes_hide_the_additions_and_the_power_off_is_said() {
    let mut state = with_rules([rule("youtube.com", SpeedMode::Original, None)]);
    state.settings.power = false;
    let items = browser_items(&english, &state);
    assert_eq!(texts(&items)[1], POWER_OFF, "right under the first switch");
    state.settings.speed_modes_off = true;
    let items = browser_items(&english, &state);
    assert!(!items.iter().any(|i| matches!(i, BrowserItem::Extra(_))));
    assert_eq!(texts(&items).len(), 1);
    // «Like the original FxSound LLC» takes the whole tab, with the modes and with these.
    for level in WindowsParity::ALL {
        state.settings.windows_parity = level;
        assert_eq!(
            SettingsTab::Browser.shown(Platform::WINDOWS, &state.settings),
            !level.speed_modes_hidden(),
            "{level:?}"
        );
    }
}

#[test]
fn every_switch_asks_for_the_other_way() {
    for on in [false, true] {
        let mut state = state(ADDITIONS_SCRIPT_REV);
        state.settings.set_speed_wide_range(on);
        state.settings.speed_keep_pitch = on;
        state.settings.speed_reverb_in_normal = on;
        state.settings.speed_reverb_in_speed = on;
        state.settings.page_tools.set_badge(on);
        let mut window = Window::new();
        for (item, action) in [
            (
                ExtraItem::WideSwitch,
                SettingsAction::SetSpeedWideRange(!on),
            ),
            (
                ExtraItem::PitchSwitch,
                SettingsAction::SetSpeedKeepPitch(!on),
            ),
            (ExtraItem::BadgeSwitch, SettingsAction::SetPageBadge(!on)),
        ] {
            let row = window.bring(&state, |other| *other == item);
            assert_eq!(window.click(&state, tick(row)), [action]);
        }
        let row = window.bring(&state, |other| *other == ExtraItem::ReverbSwitches);
        for (mode, half) in reverb_switch_rects(row) {
            assert_eq!(
                window.click(&state, tick(half)),
                [SettingsAction::SetModeReverb { mode, on: !on }]
            );
        }
    }
}

#[test]
fn a_rule_changes_its_mode_its_speed_and_goes() {
    let state = with_rules([
        rule("youtube.com", SpeedMode::Original, None),
        rule("coursera.org", SpeedMode::Speed, None),
        rule("soundcloud.com", SpeedMode::Slowed, Some(0.7)),
    ]);
    // Normal has no speed; the mode's needs no slider.
    let speed = |parts: &[CardPart]| {
        [CardPart::OwnSpeed, CardPart::Speed].map(|part| parts.contains(&part))
    };
    assert_eq!(speed(&rule_parts(&state, 0)), [false, false]);
    assert_eq!(speed(&rule_parts(&state, 1)), [true, false]);
    assert_eq!(speed(&rule_parts(&state, 2)), [true, true]);

    let mut window = Window::new();
    let is = |index| move |item: &ExtraItem| matches!(item, ExtraItem::Rule(at, _) if *at == index);
    // Unticked, the site keeps the speed it had; ticked, it takes the mode's.
    for (index, action) in [
        (1, SettingsAction::SetSiteRuleRate(1, Some(125))),
        (2, SettingsAction::SetSiteRuleRate(2, None)),
    ] {
        let card = window.bring(&state, is(index));
        let row = part_rect(card, &rule_parts(&state, index), &CardPart::OwnSpeed);
        assert_eq!(window.click(&state, tick(row)), [action]);
    }
    let card = window.bring(&state, is(2));
    let row = part_rect(card, &rule_parts(&state, 2), &CardPart::Speed);
    let moved = window.click(&state, pos2(row.right() - 10.0, row.center().y));
    assert!(
        matches!(moved.first(), Some(SettingsAction::SetSiteRuleRate(2, Some(rate))) if *rate > 90),
        "{moved:?}"
    );
    let card = window.bring(&state, is(0));
    let row = part_rect(card, &rule_parts(&state, 0), &CardPart::Site);
    assert_eq!(
        window.click(&state, remove_rect(row).center()),
        [SettingsAction::RemoveSiteRule(0)]
    );
    // The mode's list, by the keyboard: opened, one down, taken.
    let row = part_rect(card, &rule_parts(&state, 0), &CardPart::Mode);
    assert!(window.click(&state, mode_rect(row).center()).is_empty());
    window.frame(&state, Vec::new());
    let mut actions = window.press(&state, key(Key::ArrowDown, egui::Modifiers::NONE));
    actions.extend(window.press(&state, key(Key::Enter, egui::Modifiers::NONE)));
    assert_eq!(
        actions,
        [SettingsAction::SetSiteRuleMode(0, SpeedMode::ALL[1])]
    );
}

/// The state after CrossFX has taken the rule at `index` out.
fn without(state: &SettingsState, index: usize) -> SettingsState {
    let mut state = state.clone();
    assert!(state.settings.speed_site_rules.remove(index));
    state
}

#[test]
fn a_double_click_on_a_rules_cross_removes_that_rule_alone() {
    let sites = ["a.com", "b.com", "c.com", "d.com"];
    let four = with_rules(sites.map(|site| rule(site, SpeedMode::Original, None)));
    let mut window = Window::new();
    let card = window.bring(&four, |item| matches!(item, ExtraItem::Rule(0, _)));
    let row = part_rect(card, &rule_parts(&four, 0), &CardPart::Site);
    let cross = remove_rect(row).center();
    let first = [SettingsAction::RemoveSiteRule(0)];
    assert_eq!(window.click(&four, cross), first);
    // The next card's ✕ is under the pointer now. However many clicks the series has, and though
    // it is longer than the pause in all.
    let three = without(&four, 0);
    for click in 0..4 {
        assert!(window.click(&three, cross).is_empty(), "click {click}");
        for _ in 0..12 {
            window.frame(&three, Vec::new());
        }
    }
    // After a pause a click is one of its own again.
    for _ in 0..40 {
        window.frame(&three, Vec::new());
    }
    assert_eq!(window.click(&three, cross), first);
}

#[test]
fn a_key_held_down_on_a_rules_cross_removes_that_rule_alone() {
    // Two with one name, as a file written by hand can have them: the second takes the first's id.
    let mut twins =
        with_rules(["a.com", "b.com", "c.com"].map(|site| rule(site, SpeedMode::Original, None)));
    let second = twins.settings.speed_site_rules.get_mut(1);
    second.expect("a rule").site = "a.com".to_owned();
    let other =
        with_rules(["a.com", "b.com", "c.com"].map(|site| rule(site, SpeedMode::Speed, None)));
    for (state, what) in [(other, "other sites"), (twins, "twins")] {
        for held in [Key::Enter, Key::Space] {
            let mut window = Window::new();
            let card = window.bring(&state, |item| matches!(item, ExtraItem::Rule(0, _)));
            let row = part_rect(card, &rule_parts(&state, 0), &CardPart::Site);
            let cross = window.button_at(remove_rect(row).center());
            window.ctx.memory_mut(|memory| memory.request_focus(cross));
            window.frame(&state, Vec::new());
            let down = |repeat| Event::Key {
                key: held,
                physical_key: Some(held),
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::NONE,
            };
            assert_eq!(
                window.frame(&state, vec![down(false)]),
                [SettingsAction::RemoveSiteRule(0)],
                "{what}, {held:?}"
            );
            // Held for two seconds: far longer than the pause between two clicks.
            let left = without(&state, 0);
            for _ in 0..120 {
                let actions = window.frame(&left, vec![down(true)]);
                assert!(actions.is_empty(), "{what}, {held:?}: {actions:?}");
                let focused = window.ctx.memory(egui::Memory::focused);
                assert_eq!(focused, None, "{what}, {held:?}");
            }
        }
    }
}

#[test]
fn a_rule_that_does_not_act_says_why() {
    let mut state = with_rules([
        rule("youtube.com", SpeedMode::Slowed, None),
        rule("a.com", SpeedMode::Speed, None),
        rule("vimeo.com", SpeedMode::Speed, None),
        rule("b.com", SpeedMode::Speed, None),
        rule("c.com", SpeedMode::Speed, None),
        rule("eu.zoom.us", SpeedMode::Speed, None),
    ]);
    // What no window makes: a file written by hand, or by a later version.
    let rules = &mut state.settings.speed_site_rules;
    for (index, site) in [(1, "www.youtube.com"), (3, "localhost"), (4, "")] {
        rules.get_mut(index).expect("a rule").site = site.to_owned();
    }
    rules.get_mut(2).expect("a rule").mode = "backwards".to_owned();
    let said = |index| rule_parts(&state, index);
    assert!(lines(&said(0)).is_empty());
    assert_eq!(lines(&said(1)), [SITE_TWICE]);
    for index in 2..5 {
        assert_eq!(
            said(index),
            [
                CardPart::Site,
                CardPart::Line(NOT_SUPPORTED.to_owned(), BrowserTone::Status)
            ],
            "{index}: the name, the ✕ and why"
        );
    }
    assert_eq!(lines(&said(5)), [NO_EFFECT]);
    // It can be removed all the same.
    let mut window = Window::new();
    let card = window.bring(&state, |item| matches!(item, ExtraItem::Rule(4, _)));
    let row = part_rect(card, &said(4), &CardPart::Site);
    assert_eq!(
        window.click(&state, remove_rect(row).center()),
        [SettingsAction::RemoveSiteRule(4)]
    );
}

#[test]
fn a_full_list_offers_no_more_and_says_how_many_work() {
    let sites =
        |count: usize| (0..count).map(|n| rule(&format!("site{n}.com"), SpeedMode::Original, None));
    let state = with_rules(sites(MAX_SITE_RULES - 1));
    assert!(browser_items(&english, &state).contains(&BrowserItem::Extra(ExtraItem::AddSite)));
    let state = with_rules(sites(MAX_SITE_RULES));
    // Even with the form open from before.
    let editing = Editing {
        draft: Some(SiteDraft::default()),
        recording: None,
    };
    let items = browser_items_with(&english, &state, &editing);
    assert!(!items.iter().any(|item| matches!(
        item,
        BrowserItem::Extra(ExtraItem::AddSite | ExtraItem::Draft(_))
    )));
    assert!(texts(&items).contains(&"The list is full: only the first 64 rules work."));
}

#[test]
fn the_form_adds_a_site_and_says_what_is_wrong_with_it() {
    let state = with_rules([rule("youtube.com", SpeedMode::Original, None)]);
    let mut window = Window::new();
    let at = window.bring(&state, |item| *item == ExtraItem::AddSite);
    assert!(window.click(&state, tick(at)).is_empty());
    assert_eq!(window.editing().draft.map(|d| d.text), Some(String::new()));
    window.frame(&state, Vec::new());
    // The field has the keyboard at once.
    let enter = || key(Key::Enter, egui::Modifiers::NONE);
    let parts = |window: &Window| {
        window
            .layout(&state)
            .items
            .into_iter()
            .find_map(|(item, _)| match item {
                BrowserItem::Extra(ExtraItem::Draft(parts)) => Some(parts),
                _ => None,
            })
            .expect("the form")
    };
    window.frame(&state, vec![Event::Text("you tube".to_owned())]);
    assert!(lines(&parts(&window)).is_empty(), "not while it is typed");
    assert!(window.press(&state, enter()).is_empty());
    assert_eq!(lines(&parts(&window)), [NOT_A_SITE]);
    window.frame(&state, Vec::new());
    let all = egui::Modifiers::COMMAND;
    let retype = |window: &mut Window, text: &str| {
        window.press(&state, key(Key::A, all));
        window.frame(&state, vec![Event::Text(text.to_owned())]);
        window.frame(&state, Vec::new());
    };
    // A home server's address is no mistake of typing: why it is refused is said.
    for address in ["http://192.168.1.10:8096/web/", "http://nas:8096"] {
        retype(&mut window, address);
        assert!(window.press(&state, enter()).is_empty(), "{address}");
        window.frame(&state, Vec::new());
        let form = parts(&window);
        let said = lines(&form).concat();
        for why in ["IP addresses", "without a dot", "cannot have a rule"] {
            assert!(said.contains(why), "{address}: {said:?}");
        }
    }
    retype(&mut window, "https://www.youtube.com/watch?v=1");
    assert_eq!(lines(&parts(&window)), [SITE_TWICE]);
    assert!(window.press(&state, enter()).is_empty());
    window.frame(&state, Vec::new());
    retype(&mut window, "discord.com");
    assert_eq!(lines(&parts(&window)), [NO_EFFECT], "said, not refused");
    retype(&mut window, "coursera.org/learn");
    assert!(lines(&parts(&window)).is_empty());
    assert_eq!(
        window.press(&state, enter()),
        [SettingsAction::AddSiteRule {
            site: "coursera.org/learn".to_owned(),
            mode: SpeedMode::Original,
            hundredths: None,
        }]
    );
    assert_eq!(window.editing().draft, None, "the form closes");
}

#[test]
fn escape_closes_the_form_and_only_then_the_window() {
    let state = state(ADDITIONS_SCRIPT_REV);
    let mut window = Window::new();
    let at = window.bring(&state, |item| *item == ExtraItem::AddSite);
    window.click(&state, tick(at));
    window.frame(&state, Vec::new());
    let escape = || key(Key::Escape, egui::Modifiers::NONE);
    assert!(window.press(&state, escape()).is_empty());
    assert_eq!(window.editing().draft, None);
    assert_eq!(window.press(&state, escape()), [SettingsAction::Close]);
}

#[test]
fn what_was_begun_is_gone_once_the_pane_is_out_of_sight() {
    let state = state(ADDITIONS_SCRIPT_REV);
    let mut window = Window::new();
    let at = window.bring(&state, |item| *item == ExtraItem::AddSite);
    window.click(&state, tick(at));
    assert!(window.editing().draft.is_some());
    let other = SettingsState {
        tab: SettingsTab::Help,
        ..state.clone()
    };
    window.frame(&other, Vec::new());
    window.frame(&other, Vec::new());
    window.frame(&state, Vec::new());
    assert_eq!(window.editing(), Editing::default());
}

fn record(window: &mut Window, state: &SettingsState, action: PageAction) {
    let row = window.bring(state, |item| *item == ExtraItem::KeyRow(action));
    assert!(window.click(state, key_rect(row).center()).is_empty());
    assert_eq!(window.editing().recording.map(|r| r.action), Some(action));
}

#[test]
fn a_key_box_records_a_key_by_its_place_and_takes_the_keyboard_meanwhile() {
    let mut state = state(ADDITIONS_SCRIPT_REV);
    state
        .settings
        .page_tools
        .set_key(PageAction::Hold, PageKey::parse("Shift+KeyV"));
    let mut window = Window::new();
    let shift = egui::Modifiers::SHIFT;
    record(&mut window, &state, PageAction::Slower);
    // Shift alone is no answer yet; nor is a key no tool can have, which says so.
    window.press(&state, key(Key::ShiftLeft, shift));
    assert_eq!(window.editing().recording.map(|r| r.refused), Some(None));
    for unusable in [
        key(Key::ArrowLeft, egui::Modifiers::NONE),
        key(Key::Tab, egui::Modifiers::NONE),
        key(Key::Space, egui::Modifiers::NONE),
        key(Key::Enter, egui::Modifiers::NONE),
        key(Key::F5, egui::Modifiers::NONE),
        key(Key::Z, egui::Modifiers::CTRL),
        key(Key::Z, egui::Modifiers::ALT),
        placed_key(Key::Z, None, egui::Modifiers::NONE),
        Event::Copy,
    ] {
        window.frame(&state, vec![key(Key::ShiftLeft, shift)]);
        assert!(window.press(&state, unusable.clone()).is_empty());
        assert_eq!(
            window.editing().recording,
            Some(Recording {
                action: PageAction::Slower,
                refused: Some(KeyRefusal::Unusable)
            }),
            "{unusable:?}"
        );
    }
    // Another action's key is not taken from it.
    assert!(window.press(&state, key(Key::V, shift)).is_empty());
    assert!(
        texts(&browser_items_with(&english, &state, &window.editing()))
            .contains(&"Shift+V is already used: Hold to speed up")
    );
    // A Russian layout, whose letter egui has no name for, or a German one, where Z is Y's place.
    assert_eq!(
        window.press(&state, placed_key(Key::Y, Some(Key::Z), shift)),
        [SettingsAction::SetPageKey(
            PageAction::Slower,
            PageKey::parse("Shift+KeyZ")
        )]
    );
    assert_eq!(window.editing().recording, None);
}

#[test]
fn a_box_that_records_says_what_becomes_of_the_numeric_pads_keys() {
    let state = state(ADDITIONS_SCRIPT_REV);
    for refused in [None, Some(KeyRefusal::Unusable)] {
        let editing = Editing {
            draft: None,
            recording: Some(Recording {
                action: PageAction::Faster,
                refused,
            }),
        };
        let items = browser_items_with(&english, &state, &editing);
        assert!(
            texts(&items)
                .iter()
                .any(|line| line.contains("numeric pad is saved as the same key of the main part")),
            "{refused:?}"
        );
    }
    // The + is itself on either.
    assert_eq!(page_code(Key::Plus).as_deref(), Some("NumpadAdd"));
    assert_eq!(page_code(Key::Equals).as_deref(), Some("Equal"));
}

#[test]
fn escape_backspace_and_a_click_elsewhere_end_the_recording_and_not_the_window() {
    let state = state(ADDITIONS_SCRIPT_REV);
    let mut window = Window::new();
    record(&mut window, &state, PageAction::Faster);
    window.frame(&state, Vec::new());
    let pressed = window.press(&state, key(Key::Escape, egui::Modifiers::NONE));
    assert!(pressed.is_empty(), "{pressed:?}");
    assert_eq!(window.editing().recording, None);

    record(&mut window, &state, PageAction::Faster);
    assert_eq!(
        window.press(&state, key(Key::Backspace, egui::Modifiers::NONE)),
        [SettingsAction::SetPageKey(PageAction::Faster, None)]
    );
    assert_eq!(window.editing().recording, None);

    record(&mut window, &state, PageAction::Faster);
    let body = Window::body();
    window.click(&state, pos2(body.left() + 2.0, body.bottom() - 2.0));
    window.frame(&state, Vec::new());
    assert_eq!(window.editing().recording, None);
}

#[test]
fn the_keyboard_alone_records_a_key() {
    let state = state(ADDITIONS_SCRIPT_REV);
    let mut window = Window::new();
    window.bring(&state, |item| *item == ExtraItem::KeyRow(PageAction::Reset));
    window.ctx.memory_mut(|memory| {
        memory.request_focus(key_box_id(
            Id::unique("fx_settings_dialog"),
            PageAction::Reset,
        ));
    });
    window.frame(&state, Vec::new());
    window.press(&state, key(Key::Enter, egui::Modifiers::NONE));
    assert_eq!(
        window.editing().recording,
        Some(Recording {
            action: PageAction::Reset,
            refused: None
        }),
        "the Enter that began it is no key pressed"
    );
    assert_eq!(
        window.press(&state, key(Key::Num0, egui::Modifiers::NONE)),
        [SettingsAction::SetPageKey(
            PageAction::Reset,
            PageKey::parse("Digit0")
        )]
    );
}

#[test]
fn the_two_buttons_of_the_keys_work_while_they_have_something_to_do() {
    let mut state = state(ADDITIONS_SCRIPT_REV);
    let mut window = Window::new();
    let press = |window: &mut Window, state: &SettingsState, index: usize| {
        let row = window.bring(state, |item| *item == ExtraItem::KeyButtons);
        let mut at = Pos2::ZERO;
        context()
            .run_ui(RawInput::default(), |ui| {
                let labels = [english(SUGGESTED_KEYS), english(CLEAR_KEYS)];
                at = button_row(ui.ctx(), &labels, row)[index].center();
            })
            .drop_without_applying_deltas();
        window.click(state, at)
    };
    assert_eq!(
        press(&mut window, &state, 0),
        [SettingsAction::UseSuggestedPageKeys]
    );
    assert!(press(&mut window, &state, 1).is_empty(), "nothing to clear");
    state.settings.page_tools.use_suggested_keys();
    assert!(press(&mut window, &state, 0).is_empty(), "they are");
    assert_eq!(
        press(&mut window, &state, 1),
        [SettingsAction::ClearPageKeys]
    );
}

#[test]
fn a_key_given_twice_by_hand_is_said_at_the_second() {
    let mut state = state(ADDITIONS_SCRIPT_REV);
    let tools = &mut state.settings.page_tools;
    tools.set_key(PageAction::Slower, PageKey::parse("KeyQ"));
    tools.set_key(PageAction::Loop, PageKey::parse("KeyQ"));
    let items = browser_items(&english, &state);
    let after = items
        .iter()
        .position(|item| *item == BrowserItem::Extra(ExtraItem::KeyRow(PageAction::Loop)))
        .expect("the row");
    assert_eq!(items[after + 1], status("Q is already used: Slower".into()));
    assert_eq!(
        texts(&items)
            .iter()
            .filter(|line| line.contains("already used"))
            .count(),
        1
    );
}

#[test]
fn every_key_egui_tells_by_its_place_is_one_a_page_can_have() {
    let codes: HashSet<&str> = crossfx_core::page_tools::page_codes().collect();
    let mut met = HashSet::new();
    for &egui_key in Key::ALL {
        if let Some(code) = page_code(egui_key) {
            assert!(codes.contains(code.as_str()), "{egui_key:?}: {code}");
            assert!(met.insert(code), "{egui_key:?}");
        }
    }
    // Everything but the numeric pad (its + apart) and the two Japanese keys.
    for code in codes {
        let absent = (code.starts_with("Numpad") && code != "NumpadAdd")
            || ["IntlRo", "IntlYen"].contains(&code);
        assert_eq!(met.contains(code), !absent, "{code}");
    }
}

#[test]
fn a_site_the_script_excludes_is_known_here() {
    let script = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/browser/crossfx.user.js.in"),
    )
    .expect("the script");
    let excluded: HashSet<String> = script
        .lines()
        .filter_map(|line| line.strip_prefix("// @exclude"))
        .map(|line| {
            line.trim()
                .trim_start_matches("*://")
                .trim_end_matches("/*")
                .to_owned()
        })
        .collect();
    let mut known: HashSet<String> = excluded_sites().map(str::to_owned).into();
    // `*.site` in a pattern is the site too, whether or not the script names it apart.
    for site in excluded_with_subdomains() {
        known.insert(format!("*.{site}"));
        if excluded.contains(site) {
            known.insert(site.to_owned());
        }
    }
    assert_eq!(excluded, known);
    for host in ["discord.com", "ptb.discord.com", "meet.google.com"] {
        assert!(never_changed(host), "{host}");
    }
    for host in ["google.com", "notdiscord.com", "youtube.com"] {
        assert!(!never_changed(host), "{host}");
    }
}

#[test]
fn the_wide_range_widens_the_quick_values_and_a_rules_speed_follows_it() {
    let mut state = with_rules([rule("coursera.org", SpeedMode::Speed, Some(3.0))]);
    let quick = |state: &SettingsState| {
        super::super::settings::quick_value_rects(
            SpeedMode::Speed,
            state.settings.speed_wide_range,
            Rect::from_min_size(Pos2::ZERO, vec2(360.0, 26.0)),
        )
        .into_iter()
        .map(|(value, _)| hundredths(value))
        .collect::<Vec<_>>()
    };
    let shown = |state: &SettingsState, wanted: &str| {
        let mut window = Window::new();
        window.bring(state, |item| matches!(item, ExtraItem::Rule(..)));
        window.painted(state, Vec::new()).1.iter().any(
            |clipped| matches!(&clipped.shape, egui::Shape::Text(t) if t.galley.text() == wanted),
        )
    };
    assert_eq!(quick(&state).last(), Some(&135));
    assert!(shown(&state, "1.50×"), "what the site really gets");
    state.settings.set_speed_wide_range(true);
    assert_eq!(quick(&state).last(), Some(&400));
    assert!(shown(&state, "3.00×"));
}

#[test]
fn the_cards_keep_their_rows_inside_in_every_language() {
    let mut state = with_rules([
        rule("music.youtube.com", SpeedMode::SlowedReverb, Some(0.7)),
        rule("discord.com", SpeedMode::Speed, None),
    ]);
    state.settings.page_tools.use_suggested_keys();
    let editing = Editing {
        draft: Some(SiteDraft {
            text: "x".to_owned(),
            mode: SpeedMode::Speed,
            hundredths: Some(140),
            tried: true,
            focused: true,
        }),
        recording: Some(Recording {
            action: PageAction::Hold,
            refused: Some(KeyRefusal::Unusable),
        }),
    };
    let ctx = context();
    let width = browser_column_width(Window::body());
    for language in &crossfx_core::i18n::LANGUAGES {
        let tr = crate::speed::tests::table(language.code);
        ctx.run_ui(RawInput::default(), |ui| {
            let items = browser_items_with(&tr, &state, &editing);
            let layout = browser_layout(ui.ctx(), &tr, &state, items, Pos2::ZERO, width);
            let mut bottom = 0.0;
            for (item, rect) in &layout.items {
                assert!(rect.top() >= bottom - 0.01, "{}: {item:?}", language.code);
                bottom = rect.bottom();
                let BrowserItem::Extra(ExtraItem::Rule(_, parts) | ExtraItem::Draft(parts)) = item
                else {
                    continue;
                };
                let (rows, height) = card_layout(ui.ctx(), &tr, parts, rect.min, width);
                assert!((height - rect.height()).abs() < 0.01);
                assert!(rows.iter().all(|row| rect.contains_rect(*row)));
                assert!(rows.windows(2).all(|w| w[0].bottom() <= w[1].top()));
            }
        })
        .drop_without_applying_deltas();
    }
}
