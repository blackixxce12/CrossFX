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
        quit_asked: false,
        record_holds_claims: false,
        last_restart: None,
        now: now(),
    }
}

const REPAIR_AND_RESTART: Plan = Plan {
    repair: true,
    restart: true,
    disengage_apo: true,
};
const RESTART: Plan = Plan {
    repair: false,
    restart: true,
    disengage_apo: true,
};
const REPAIR: Plan = Plan {
    repair: true,
    restart: false,
    disengage_apo: true,
};
const NOTHING: Plan = Plan {
    repair: false,
    restart: false,
    disengage_apo: true,
};
/// A guard that is not free: not another instance's or the original's place, or a session ending.
const BLOCKED: Plan = Plan {
    repair: false,
    restart: false,
    disengage_apo: false,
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
    // Review C e26-1 and ap4-1: ended by the user through another program, not a crash.
    assert!(
        !is_exception(0xCFFF_FFFF),
        "closed from the not responding dialog"
    );
    assert!(!is_exception(0xFFFF_FFFF), "Stop-Process, Process.Kill");
    assert!(is_exception(0xE06D_7363), "an unhandled C++ exception");
    assert_eq!(decide(&crashed(0xCFFF_FFFF)), NOTHING);
    assert_eq!(decide(&crashed(0xFFFF_FFFF)), NOTHING);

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
        assert_eq!(decide(&facts), BLOCKED, "{what}");
        // Even with no claimed defaults, the APO duty is held back too.
        facts.record_holds_claims = false;
        assert_eq!(decide(&facts), BLOCKED, "{what}: APO");
    }
    // A free guard with no claims still disengages the APO, whatever the exit code.
    for code in [FAST_FAIL, KILLED, 0] {
        let plan = decide(&crashed(code));
        assert!(plan.disengage_apo, "{code:#x}");
        assert!(!plan.repair, "{code:#x}");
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

/// Review C e26-2: a crash on the way out of a quit the user chose is not restarted — the
/// program the user just ended does not come back — but the defaults it may have left behind are
/// still given back.
#[test]
fn a_crash_on_the_way_out_of_the_user_s_quit_is_no_restart_but_still_a_repair() {
    for code in [FAST_FAIL, ACCESS_VIOLATION, 0xE06D_7363] {
        let mut facts = crashed(code);
        facts.quit_asked = true;
        assert_eq!(decide(&facts), NOTHING, "{code:#x}");
        facts.record_holds_claims = true;
        assert_eq!(decide(&facts), REPAIR, "{code:#x}");
        // Not told of a quit, it is the crash it was.
        facts.quit_asked = false;
        assert_eq!(decide(&facts), REPAIR_AND_RESTART, "{code:#x}");
    }

    let dir = scratch("quit-asked");
    let mark = Mark::at(dir.join(MARK_FILE));
    let mut facts = crashed(FAST_FAIL);
    facts.quit_asked = true;
    facts.record_holds_claims = true;
    let repaired = RefCell::new(false);
    let plan = conclude(
        &facts,
        &mark,
        || true,
        || *repaired.borrow_mut() = true,
        || false,
        || panic!("no start after the user's quit"),
    );
    assert!(*repaired.borrow(), "the repair stands");
    assert_eq!(plan, REPAIR);
    assert_eq!(
        mark.read(),
        None,
        "and no mark of a restart that was not made"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_quit_event_is_named_for_its_parent_in_the_session_s_own_namespace() {
    assert_eq!(quit_event_name(4242), "Local\\CrossFX-guard-quit-4242");
    assert_ne!(quit_event_name(4242), quit_event_name(4243));
    // Never `Global\`: another session's program cannot make or set it.
    assert!(!quit_event_name(1).starts_with("Global"));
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
        || {
            order.borrow_mut().push("disengage");
            true
        },
        || order.borrow_mut().push("repair"),
        || {
            order.borrow_mut().push("leaving?");
            false
        },
        || {
            assert_eq!(mark.read(), Some(now()), "written before the start");
            order.borrow_mut().push("start");
            Ok(())
        },
    );
    assert_eq!(plan, REPAIR_AND_RESTART);
    assert_eq!(
        *order.borrow(),
        ["disengage", "repair", "leaving?", "start"]
    );
    // The restarted instance crashing at once: no second start.
    let mut again = crashed(FAST_FAIL);
    again.now = now() + Duration::from_secs(70);
    again.last_restart = mark.read();
    let plan = conclude(
        &again,
        &mark,
        || true,
        || {},
        || false,
        || panic!("no second start"),
    );
    assert_eq!(plan, NOTHING);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session end that arrives while the repair runs (review pc3): the repair stands, but no restart
/// is made into the ending session and no mark is written.
#[test]
fn a_session_end_during_the_repair_holds_the_restart_and_its_mark_back() {
    let dir = scratch("leaving");
    let mark = Mark::at(dir.join(MARK_FILE));
    let mut facts = crashed(FAST_FAIL);
    facts.record_holds_claims = true;
    let repaired = RefCell::new(false);
    let plan = conclude(
        &facts,
        &mark,
        || true,
        || *repaired.borrow_mut() = true,
        || true,
        || panic!("no start into an ending session"),
    );
    assert!(*repaired.borrow());
    assert_eq!(
        plan,
        Plan {
            repair: true,
            restart: false,
            disengage_apo: true,
        }
    );
    assert_eq!(mark.read(), None, "no mark");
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
        || true,
        || {},
        || false,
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

/// The uninstallers' line (1.1.5): exactly `crossfx.exe --uninstalling`, nothing before or after
/// it, and never a guard's.
#[test]
fn only_the_exact_uninstalling_line_is_the_uninstallers() {
    let line = |args: &[&str]| -> Vec<OsString> { args.iter().map(OsString::from).collect() };
    assert!(uninstalling(&line(&["crossfx.exe", "--uninstalling"])));
    assert!(uninstalling(&line(&[
        r"C:\Program Files\CrossFX\crossfx.exe",
        UNINSTALLING_FLAG
    ])));
    assert!(!uninstalling(&line(&["crossfx.exe"])));
    assert!(!uninstalling(&line(&[
        "crossfx.exe",
        "--uninstalling",
        "--hide"
    ])));
    assert!(!uninstalling(&line(&[
        "crossfx.exe",
        "--hide",
        "--uninstalling"
    ])));
    assert!(!uninstalling(&line(&["crossfx.exe", "--uninstalling=1"])));
    assert!(!uninstalling(&line(&["crossfx.exe", "--Uninstalling"])));
    assert!(!uninstalling(&line(&["crossfx.exe", "--guard", "4242"])));
    assert_eq!(guard_pid(&line(&["crossfx.exe", "--uninstalling"])), None);
}

/// The uninstallers wait for `--uninstalling` without a limit of their own: it ends itself within
/// a quarter of a minute, the lock's wait included, and the guard waits for it longer than that.
#[test]
fn the_uninstalling_run_is_short_and_the_guard_outwaits_it() {
    assert!(UNINSTALLING_LIMIT <= Duration::from_secs(20));
    assert!(UNINSTALLING_LOCK_WAIT < UNINSTALLING_LIMIT);
    assert!(GUARD_LOCK_WAIT > UNINSTALLING_LIMIT);
}

/// One lock for the user's account, whatever session the uninstaller's process runs in.
#[test]
fn the_repair_s_lock_is_the_user_s_across_sessions() {
    assert_eq!(
        repair_lock_name("S-1-5-21-1-2-3-1001"),
        r"Global\CrossFX-repair-S-1-5-21-1-2-3-1001"
    );
    assert_ne!(
        repair_lock_name("S-1-5-21-1-2-3-1001"),
        repair_lock_name("S-1-5-21-1-2-3-1002")
    );
}

#[test]
fn the_user_s_mark_is_crossfx_s_own_and_local_to_the_machine() {
    // T-U21: only built, nothing read or written there.
    let Some(path) = Mark::of_user().path().map(std::path::Path::to_path_buf) else {
        return;
    };
    // The folder is the platform's own name for CrossFX's local data: CrossFX on Windows, crossfx
    // on Linux, where the guard never runs but the path is still built.
    assert_eq!(
        path.file_name(),
        Some(std::ffi::OsStr::new(MARK_FILE)),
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

/// The guard's command lines (review pc5): the image quoted as Windows reads its first token, the
/// flags as they are.
#[test]
fn the_command_line_quotes_the_image_and_keeps_the_flags() {
    let image = PathBuf::from(r"C:\Program Files\CrossFX\crossfx.exe");
    assert_eq!(
        command_line(&image, &[GUARD_FLAG, "4242"]),
        r#""C:\Program Files\CrossFX\crossfx.exe" --guard 4242"#
    );
    assert_eq!(
        command_line(&image, &restart_args()),
        r#""C:\Program Files\CrossFX\crossfx.exe" --hide --after-crash"#
    );
    assert_eq!(
        command_line(&image, &["a b", ""]),
        r#""C:\Program Files\CrossFX\crossfx.exe" "a b" """#
    );
}

/// The guard's log (review pc4): appended to across guards, started afresh past its cap with the
/// old one kept once.
#[test]
fn the_guard_s_log_is_appended_to_and_capped() {
    use std::io::Write as _;
    let dir = scratch("log");
    let mut log = open_log(&dir).expect("opened");
    writeln!(log, "first guard").expect("written");
    drop(log);
    let mut log = open_log(&dir).expect("opened again");
    writeln!(log, "second guard").expect("written");
    drop(log);
    let text = std::fs::read_to_string(dir.join(GUARD_LOG)).expect("read");
    assert_eq!(text, "first guard\nsecond guard\n");
    let big = vec![b'x'; usize::try_from(GUARD_LOG_CAP).unwrap() + 1];
    std::fs::write(dir.join(GUARD_LOG), &big).expect("a full log");
    let mut log = open_log(&dir).expect("opened past the cap");
    writeln!(log, "fresh").expect("written");
    drop(log);
    assert_eq!(
        std::fs::read_to_string(dir.join(GUARD_LOG)).expect("read"),
        "fresh\n"
    );
    assert_eq!(
        std::fs::metadata(dir.join(GUARD_LOG_OLD))
            .expect("kept")
            .len(),
        GUARD_LOG_CAP + 1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A writer that keeps every `write` call apart.
#[derive(Default)]
struct Writes(Vec<Vec<u8>>);

impl std::io::Write for Writes {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A line of the guard's log goes in one write, its line end with it (n11s-flaky): an
/// append-only handle then adds it whole, whoever else appends at the same moment.
#[test]
fn a_log_line_is_one_write() {
    let mut writes = Writes::default();
    append_line(&mut writes, "crossfx 7 --after-crash: a line").expect("written");
    assert_eq!(writes.0, [b"crossfx 7 --after-crash: a line\n".to_vec()]);
}

/// Many threads appending to one log through their own handles, as the tests' headless
/// applications and the guard do: every line comes out whole.
#[test]
fn lines_appended_from_many_threads_stay_whole() {
    let dir = scratch("threads");
    std::fs::create_dir_all(&dir).expect("the folder");
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    let mut log = open_log(&dir).expect("opened");
                    append_line(
                        &mut log,
                        &format!("crossfx {t} line {i} of thread {t} ends here"),
                    )
                    .expect("written");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("the thread");
    }
    let text = std::fs::read_to_string(dir.join(GUARD_LOG)).expect("read");
    let _ = std::fs::remove_dir_all(&dir);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 400, "{text}");
    for line in lines {
        let words: Vec<&str> = line.split(' ').collect();
        assert!(
            words.len() == 9 && words[1] == words[6] && words[8] == "here",
            "a torn line: {line:?}"
        );
    }
}
