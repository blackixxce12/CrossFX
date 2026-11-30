//! T-U16 and T-U31: the crash guard's decisions as a pure function, and the mark (the driver design
//! §4.8, D14, D30). T-U21's rule for the mark's folder too.

use std::cell::RefCell;

use super::*;

/// An access violation (`STATUS_ACCESS_VIOLATION`).
const ACCESS_VIOLATION: u32 = 0xC000_0005;
/// Rust's `abort` through `__fastfail` (`STATUS_STACK_BUFFER_OVERRUN`): `panic = "abort"`.
const FAST_FAIL: u32 = 0xC000_0409;
/// `taskkill /F` and Task Manager's "End task".
const KILLED: u32 = 1;

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_764_500_000)
}

/// A parent that crashed after five minutes, with nothing else in the way and no mark.
fn crashed(code: u32) -> Facts {
    Facts {
        exit_code: code,
        ran_for: Duration::from_secs(300),
        session_ending: false,
        original_running: false,
        another_instance: false,
        record_holds_claims: false,
        last_restart: None,
        now: now(),
    }
}

const REPAIR_AND_RESTART: Plan = Plan {
    repair: true,
    restart: true,
};
const RESTART: Plan = Plan {
    repair: false,
    restart: true,
};
const REPAIR: Plan = Plan {
    repair: true,
    restart: false,
};
const NOTHING: Plan = Plan {
    repair: false,
    restart: false,
};

#[test]
fn only_an_exception_exit_restarts() {
    assert!(is_exception(FAST_FAIL));
    assert!(is_exception(ACCESS_VIOLATION));
    assert!(is_exception(0xC000_0374), "a heap corruption");
    assert!(!is_exception(0));
    assert!(!is_exception(KILLED));
    assert!(
        !is_exception(0x8000_0003),
        "a warning's severity is no crash"
    );
    assert!(!is_exception(0x4000_0015), "nor an informational one");
    assert!(!is_exception(259), "STILL_ACTIVE");

    assert_eq!(decide(&crashed(FAST_FAIL)), RESTART);
    assert_eq!(decide(&crashed(ACCESS_VIOLATION)), RESTART);
    // A clean exit, and the user's kill: never.
    assert_eq!(decide(&crashed(0)), NOTHING);
    assert_eq!(decide(&crashed(KILLED)), NOTHING);
}

#[test]
fn a_crash_within_the_first_minute_is_not_restarted() {
    let mut facts = crashed(FAST_FAIL);
    facts.ran_for = Duration::from_secs(59);
    assert_eq!(decide(&facts), NOTHING);
    facts.ran_for = MIN_RUN;
    assert_eq!(decide(&facts), RESTART, "at least 60 s");
}

#[test]
fn a_restart_within_ten_minutes_of_the_last_holds_the_next_back() {
    let mut facts = crashed(FAST_FAIL);
    facts.last_restart = Some(now() - Duration::from_secs(9 * 60));
    assert_eq!(decide(&facts), NOTHING);
    facts.last_restart = Some(now() - RESTART_GAP);
    assert_eq!(decide(&facts), NOTHING, "more than 10 minutes");
    facts.last_restart = Some(now() - RESTART_GAP - Duration::from_secs(1));
    assert_eq!(decide(&facts), RESTART);
    // A mark far in the future says nothing; one just ahead (the clock moved) still holds back.
    facts.last_restart = Some(now() + Duration::from_secs(24 * 3600));
    assert_eq!(decide(&facts), RESTART);
    facts.last_restart = Some(now() + Duration::from_secs(60));
    assert_eq!(decide(&facts), NOTHING);
}

#[test]
fn the_guard_s_exceptions_hold_back_the_repair_and_the_restart() {
    for (what, change) in [
        (
            "the session ends",
            (|f: &mut Facts| f.session_ending = true) as fn(&mut Facts),
        ),
        ("the original runs", |f: &mut Facts| {
            f.original_running = true
        }),
        ("another instance answers", |f: &mut Facts| {
            f.another_instance = true
        }),
    ] {
        let mut facts = crashed(FAST_FAIL);
        facts.record_holds_claims = true;
        change(&mut facts);
        assert_eq!(decide(&facts), NOTHING, "{what}");
    }
}

#[test]
fn the_record_decides_the_repair_and_the_exit_code_the_restart() {
    // A crash before the lane claimed, or in `none`: the record is empty, and it still restarts.
    assert_eq!(decide(&crashed(FAST_FAIL)), RESTART);
    // A crash holding a claim: the repair, then the restart.
    let mut facts = crashed(FAST_FAIL);
    facts.record_holds_claims = true;
    assert_eq!(decide(&facts), REPAIR_AND_RESTART);
    // `taskkill /F` holding a claim (T-M8): the defaults back, no restart.
    let mut facts = crashed(KILLED);
    facts.record_holds_claims = true;
    assert_eq!(decide(&facts), REPAIR);
    // A clean exit leaves no claim: nothing.
    assert_eq!(decide(&crashed(0)), NOTHING);
}

/// A scratch folder of this test's own, inside the temporary folder the run was given.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crossfx-guard-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn the_mark_is_written_before_the_start_and_the_repair_comes_first() {
    let dir = scratch("order");
    let mark = Mark::at(dir.join(MARK_FILE));
    let order = RefCell::new(Vec::new());
    let mut facts = crashed(FAST_FAIL);
    facts.record_holds_claims = true;
    let plan = conclude(
        &facts,
        &mark,
        || order.borrow_mut().push("repair"),
        || {
            assert_eq!(mark.read(), Some(now()), "written before the start");
            order.borrow_mut().push("start");
            Ok(())
        },
    );
    assert_eq!(plan, REPAIR_AND_RESTART);
    assert_eq!(*order.borrow(), ["repair", "start"]);
    // The restarted instance crashing at once: no second start.
    let mut again = crashed(FAST_FAIL);
    again.now = now() + Duration::from_secs(70);
    again.last_restart = mark.read();
    let plan = conclude(&again, &mark, || {}, || panic!("no second start"));
    assert_eq!(plan, NOTHING);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mark_that_cannot_be_written_is_no_restart() {
    let dir = scratch("unwritable");
    std::fs::create_dir_all(&dir).expect("scratch folder");
    // The mark's path is a folder: nothing can be written there.
    let path = dir.join(MARK_FILE);
    std::fs::create_dir_all(&path).expect("a folder in the mark's place");
    let plan = conclude(
        &crashed(FAST_FAIL),
        &Mark::at(path),
        || {},
        || panic!("no start without its mark"),
    );
    assert_eq!(plan, NOTHING);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_or_corrupt_mark_counts_as_long_ago() {
    let dir = scratch("corrupt");
    let mark = Mark::at(dir.join(MARK_FILE));
    assert_eq!(mark.read(), None, "no mark");
    std::fs::create_dir_all(&dir).expect("scratch folder");
    for text in [
        "",
        "restarted = 12",
        "restarted = \"yesterday\"",
        "not toml ]]",
    ] {
        std::fs::write(dir.join(MARK_FILE), text).expect("a corrupt mark");
        let mut facts = crashed(FAST_FAIL);
        facts.last_restart = mark.read();
        assert_eq!(facts.last_restart, None, "{text:?}");
        assert_eq!(decide(&facts), RESTART, "{text:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_mark_reads_back_to_the_tick() {
    let at = now() + Duration::from_nanos(123_456_700);
    assert_eq!(parse_mark(&render_mark(at)), Some(at));
    assert!(
        render_mark(now()).contains("restarted = \"2025-11-30T"),
        "{}",
        render_mark(now())
    );
}

#[test]
fn only_the_exact_guard_line_is_a_guard() {
    let line = |args: &[&str]| -> Vec<OsString> { args.iter().map(OsString::from).collect() };
    assert_eq!(
        guard_pid(&line(&["crossfx.exe", "--guard", "4242"])),
        Some(4242)
    );
    assert_eq!(guard_pid(&line(&["crossfx.exe", "--guard", "0"])), None);
    assert_eq!(guard_pid(&line(&["crossfx.exe", "--guard", "x"])), None);
    assert_eq!(guard_pid(&line(&["crossfx.exe", "--guard"])), None);
    assert_eq!(
        guard_pid(&line(&["crossfx.exe", "--guard", "4242", "--hide"])),
        None
    );
    assert_eq!(guard_pid(&line(&["crossfx.exe", "--hide"])), None);
    assert_eq!(restart_args(), ["--hide", "--after-crash"]);
}

#[test]
fn the_user_s_mark_is_crossfx_s_own_and_local_to_the_machine() {
    // T-U21: only built, nothing read or written there.
    let Some(path) = Mark::of_user().path().map(std::path::Path::to_path_buf) else {
        return;
    };
    assert!(
        path.ends_with(std::path::Path::new("CrossFX").join(MARK_FILE)),
        "{path:?}"
    );
    assert_eq!(
        path.parent(),
        crossfx_core::Settings::local_dir().as_deref()
    );
    assert!(
        !path
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("fxsound")),
        "never the original's own folder: {path:?}"
    );
}
