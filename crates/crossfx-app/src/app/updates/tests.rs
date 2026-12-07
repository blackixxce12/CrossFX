use std::time::Duration;

use super::*;
use crate::updates::tests::{Fake, release};
use crate::updates::{AFTER_START, DAY};

const NOW: i64 = 1_800_000_000;

/// An app that asks `fake`, as version 1.1.1, with consent; its state file is in the folder.
fn serving(fake: &Arc<Fake>) -> (App, Instant, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = App::headless_for_tests();
    let started = serve(&mut app, fake, &dir);
    app.settings.update_check = Some(true);
    (app, started, dir)
}

/// A start of the program: what is kept is read from the folder again.
fn serve(app: &mut App, fake: &Arc<Fake>, dir: &tempfile::TempDir) -> Instant {
    app.serve_updates_with(
        Arc::<Fake>::clone(fake),
        Some(dir.path().join("update-check.toml")),
        true,
        &Waker::new(),
    );
    let updates = app.help_tools.updates.as_mut().expect("served");
    updates.running = "1.1.1";
    updates.started
}

/// Poll until the check under way has ended.
fn settle(app: &mut App, now: Instant, unix: i64) {
    for _ in 0..1000 {
        app.tend_updates(now, unix);
        if app.help_tools.updates.as_ref().unwrap().check.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the check did not end");
}

fn kept(app: &App) -> &Kept {
    &app.help_tools.updates.as_ref().unwrap().kept
}

/// Notifications that arrive at the test.
struct Delivered(crossbeam_channel::Sender<Message>);

impl crate::notify::Sink for Delivered {
    fn deliver(&mut self, message: &Message, _replaces: Option<u32>) -> Option<u32> {
        let _ = self.0.send(message.clone());
        Some(1)
    }
}

#[test]
fn github_is_asked_with_consent_a_minute_after_the_start_and_once_a_day_across_restarts() {
    let fake = Arc::new(Fake::new([
        Ok(release("v1.1.1")),
        Err(Failure::other("offline")),
        Ok(release("v1.1.1")),
    ]));
    let (mut app, started, dir) = serving(&fake);
    let later = started + AFTER_START;

    app.settings.update_check = None;
    settle(&mut app, later, NOW);
    app.settings.update_check = Some(false);
    settle(&mut app, later, NOW);
    app.settings.update_check = Some(true);
    settle(&mut app, later - Duration::from_secs(1), NOW);
    assert_eq!(fake.asked().len(), 0);

    settle(&mut app, later, NOW);
    assert_eq!(fake.asked().len(), 1);
    settle(&mut app, later, NOW + DAY - 1);
    // Another start, the same day.
    let started = serve(&mut app, &fake, &dir);
    let later = started + AFTER_START;
    settle(&mut app, later, NOW + DAY - 1);
    assert_eq!(fake.asked().len(), 1);

    // A failure counts as the day's request, and says nothing.
    settle(&mut app, later, NOW + DAY);
    assert_eq!(fake.asked().len(), 2);
    settle(&mut app, later, NOW + DAY + 1);
    assert_eq!(fake.asked().len(), 2);
    assert_eq!(kept(&app).checked, Some(NOW));
    assert!(app.help_tools.updates.as_ref().unwrap().failure.is_none());
    assert_eq!(app.state.notification, None);

    // The clock set back: a day from then on.
    settle(&mut app, later, NOW - 10 * DAY);
    assert_eq!(fake.asked().len(), 2);
    settle(&mut app, later, NOW - 9 * DAY);
    assert_eq!(fake.asked().len(), 3);
}

#[test]
fn a_daily_check_that_cannot_be_written_down_is_not_made() {
    let fake = Arc::new(Fake::new([Ok(release("v1.1.2"))]));
    let (mut app, started, dir) = serving(&fake);
    std::fs::write(dir.path().join("file"), "").unwrap();
    app.help_tools.updates.as_mut().unwrap().file = Some(dir.path().join("file/kept.toml"));
    settle(&mut app, started + AFTER_START, NOW);
    settle(&mut app, started + AFTER_START, NOW + 1);
    assert_eq!(fake.asked().len(), 0);
}

#[test]
fn a_newer_version_is_told_once_in_the_window_after_the_notice_that_is_up() {
    let fake = Arc::new(Fake::new([Ok(release("v1.1.2"))]));
    let (mut app, started, dir) = serving(&fake);
    let later = started + AFTER_START;
    app.set_window_shown(true);
    app.set_window_focused(true);
    app.raise_notice("another notice");
    settle(&mut app, later, NOW);
    assert_eq!(app.state.notification.as_deref(), Some("another notice"));
    app.state.dismiss_notification();
    app.tend_updates(later, NOW);
    assert_eq!(app.state.notification, Some(tr_args(AVAILABLE, &["1.1.2"])));
    assert_eq!(app.state.notice_link, Some(NoticeLink::NewRelease));
    assert_eq!(
        app.new_release().unwrap().page(),
        "https://github.com/blackixxce12/CrossFX/releases/tag/v1.1.2"
    );

    app.state.dismiss_notification();
    app.tend_updates(later, NOW);
    let started = serve(&mut app, &fake, &dir);
    app.tend_updates(started + AFTER_START, NOW);
    assert_eq!(app.state.notification, None);
    // Settings goes on saying it.
    assert!(app.updates_pane().newer);
}

#[test]
fn out_of_sight_a_newer_version_is_a_notification_and_hidden_ones_wait_for_the_window() {
    // With no window, and with one open behind another program's.
    for behind in [false, true] {
        let fake = Arc::new(Fake::new([Ok(release("v1.1.2"))]));
        let (mut app, started, _dir) = serving(&fake);
        let later = started + AFTER_START;
        app.set_window_shown(behind);
        let (tx, rx) = crossbeam_channel::unbounded();
        app.notifier = crate::notify::Notifier::with_sink(true, Delivered(tx));
        settle(&mut app, later, NOW);
        assert_eq!(kept(&app).told, None);
        assert_eq!(app.state.notification, None);
        app.notifier.set_hidden(false);
        app.tend_updates(later, NOW);
        app.tend_updates(later, NOW);
        let message = rx.recv_timeout(Duration::from_secs(5)).expect("told");
        assert_eq!(
            message.link.expect("its button").url,
            "https://github.com/blackixxce12/CrossFX/releases/tag/v1.1.2"
        );
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        assert_eq!(kept(&app).told.as_deref(), Some("v1.1.2"));
        assert_eq!(app.state.notification, None);
    }
}

#[test]
fn with_notifications_hidden_a_newer_version_waits_for_the_window_s_focus() {
    let fake = Arc::new(Fake::new([Ok(release("v1.1.2"))]));
    let (mut app, started, _dir) = serving(&fake);
    let later = started + AFTER_START;
    let (tx, _rx) = crossbeam_channel::unbounded();
    app.notifier = crate::notify::Notifier::with_sink(true, Delivered(tx));
    app.set_window_shown(true);
    settle(&mut app, later, NOW);
    assert_eq!(kept(&app).told, None);
    assert_eq!(app.state.notification, None);
    app.set_window_focused(true);
    app.tend_updates(later, NOW);
    assert_eq!(app.state.notification, Some(tr_args(AVAILABLE, &["1.1.2"])));
    assert_eq!(kept(&app).told.as_deref(), Some("v1.1.2"));
}

#[test]
fn check_now_works_with_the_switch_off_and_says_what_came_of_it() {
    let fake = Arc::new(Fake::new([
        Err(Failure::other("offline")),
        Err(Failure::NoCurl),
        Ok(release("v1.1.1")),
        Ok(release("v1.1.2")),
    ]));
    let (mut app, started, _dir) = serving(&fake);
    app.settings.update_check = Some(false);
    assert_eq!(app.updates_pane(), UpdatesPane::default());
    let mut said = Vec::new();
    for asked in 1..=4 {
        app.check_for_updates();
        // Pressed again while it runs: one request.
        app.check_for_updates();
        assert!(app.updates_pane().checking);
        assert_eq!(app.updates_pane().line, Some(tr(CHECKING)));
        settle(&mut app, started, NOW);
        assert_eq!(fake.asked().len(), asked);
        said.push(app.updates_pane());
    }
    let pane = |line: String, newer| UpdatesPane {
        checking: false,
        line: Some(line),
        newer,
    };
    assert_eq!(said[0], pane(tr(CHECK_FAILED), false));
    assert_eq!(said[1], pane(tr(CURL_NEEDED), false));
    // Today, or yesterday if midnight came in between.
    assert!(said[2].line.is_some() && !said[2].newer);
    assert_eq!(said[3], pane(tr_args(AVAILABLE, &["1.1.2"]), true));
    // Whoever asked has been told.
    assert_eq!(kept(&app).told.as_deref(), Some("v1.1.2"));
    assert_eq!(app.state.notification, None);
}

#[test]
fn the_day_of_the_last_answer_is_counted_where_the_user_is() {
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(4));
    // 2027-01-15 08:00:00 UTC, noon there.
    let said = |before: i64| up_to_date(NOW - before, NOW, &zone);
    assert_eq!(said(0), Some(tr(CHECKED_TODAY)));
    assert_eq!(said(12 * 3600), Some(tr(CHECKED_TODAY)));
    assert_eq!(said(12 * 3600 + 1), Some(tr(CHECKED_YESTERDAY)));
    assert_eq!(said(2 * DAY), Some(tr_args(CHECKED_ON, &["2027-01-13"])));
    assert_eq!(said(-2 * DAY), Some(tr_args(CHECKED_ON, &["2027-01-17"])));
    assert_eq!(up_to_date(i64::MAX, NOW, &zone), None);
}

#[test]
fn the_question_is_due_until_it_is_answered_and_never_where_packages_update() {
    let fake = Arc::new(Fake::default());
    let mut app = App::headless_for_tests();
    assert!(!app.update_question_due(), "no test is asked");
    let dir = tempfile::tempdir().expect("tempdir");
    serve(&mut app, &fake, &dir);
    assert!(app.update_question_due());
    app.help_tools.updates.as_mut().unwrap().asks = false;
    assert!(!app.update_question_due());
    app.help_tools.updates.as_mut().unwrap().asks = true;
    for answer in [false, true] {
        app.set_update_check(answer);
        assert_eq!(app.settings.update_check, Some(answer));
        assert!(!app.update_question_due());
    }
}

/// Poll until the diagnostics' thread is done; the lines seen on the way.
fn diagnostics_lines(app: &mut App) -> Vec<String> {
    let mut lines = Vec::new();
    for _ in 0..3000 {
        app.tend_diagnostics();
        let pane = app.diagnostics_pane();
        if let Some(line) = pane.line
            && lines.last() != Some(&line)
        {
            lines.push(line);
        }
        if !pane.busy {
            return lines;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the diagnostics did not end");
}

#[test]
fn the_diagnostics_are_saved_off_the_gui_thread_and_the_pane_says_how_it_went() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = App::headless_for_tests();
    app.help_tools.waker = Some(Waker::new());
    let sources = |app: &App| Sources {
        self_test: crate::selftest::Environment::for_prefix(dir.path()),
        local_dir: None,
        probe: false,
        ..app.diagnostics_sources()
    };

    let path = dir.path().join("report.txt");
    let (to, from) = (path.clone(), sources(&app));
    app.save_diagnostics_with(move || Some((to, from)));
    assert!(app.diagnostics_pane().busy);
    // A second press while the first is under way does nothing.
    app.save_diagnostics_with(|| panic!("asked twice"));
    assert_eq!(
        diagnostics_lines(&mut app).last(),
        Some(&tr_args(DIAGNOSTICS_SAVED, &["report.txt"]))
    );
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("\"schema\""), "{text}");

    let (to, from) = (path.join("no-folder.txt"), sources(&app));
    app.save_diagnostics_with(move || Some((to, from)));
    assert_eq!(
        diagnostics_lines(&mut app).last(),
        Some(&tr_args(COULD_NOT_SAVE, &["no-folder.txt"]))
    );

    // Cancelled.
    app.save_diagnostics_with(|| None);
    assert_eq!(diagnostics_lines(&mut app), Vec::<String>::new());
}
