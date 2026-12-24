//! What CrossFX asks of the desktop that each system answers in its own way: a link opened in the
//! browser, a folder shown in the file manager, a start at log-in, the desktop's language, the
//! terminal CrossFX was started from.
//!
//! One function for each, the same on both systems, so that the window, the notifications and the
//! settings pane never ask which system they run on, and never spawn an opener of their own: on
//! Linux every one they spawned is a child that has to be reaped, and a copy that forgot to was a
//! zombie under CrossFX — a tray application that runs for the whole session — for every click.
//!
//! | | Linux | Windows |
//! |---|---|---|
//! | [`open_url`], [`open_folder`] | `xdg-open` | `ShellExecuteW` (`win::shell`) |
//! | [`open_device_page`] | nothing | `ms-settings:`, or `mmsys.cpl` (`win::shell`) |
//! | [`notices_dir`] | the package's documentation folder | the folder of `crossfx.exe` |
//! | [`cable_missing`] | `false`: no cable is needed | no virtual cable among the endpoints (`crossfx_audio::InstalledCables`) |
//! | [`autostart_enabled`], [`set_autostart`] | `~/.config/autostart/io.github.blackixxce12.CrossFX.desktop` ([`AUTOSTART_ENTRY`]) | `HKCU\…\Run`, `CrossFX` (`win::autostart`) |
//! | [`adopt_desktop_language`] | the session's `LANG`, as it is | the first preferred language, as `LANG` (`win::language`) |
//! | [`attach_parent_console`], [`release_terminal`], [`on_the_terminal`] | the terminal, as it is | `AttachConsole`, `FreeConsole` (`win::session`) |

use std::io::Write;
use std::path::{Path, PathBuf};

/// Open `url` in the user's browser.
///
/// Only `http` and `https`: every caller passes a link of CrossFX's own, and anything else handed
/// on — `file:`, a path, a scheme with a handler — would be a way to run a program. Never through
/// a shell: the original's `URL::launchInDefaultBrowser()` (`FxSystemTrayView.cpp:280-283`) hands
/// the string to one, which makes any URL that reaches it a command line.
///
/// # Errors
///
/// A sentence for the log: the URL was refused, or the desktop could not open it.
pub fn open_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("only http and https links are opened".to_owned());
    }
    #[cfg(target_os = "linux")]
    {
        spawn_xdg_open(std::ffi::OsStr::new(url))
    }
    #[cfg(windows)]
    {
        crate::win::shell::open_url(url)
    }
}

/// Whether CrossFX could offer VB-CABLE to a user who has no virtual cable: on Windows, the
/// active endpoints hold no cable of any maker's (`crossfx_audio::InstalledCables::cable`, read
/// only). The original FxSound's driver is no cable: the microphone lane cannot stand on it.
/// `false` when the endpoints cannot be listed — there is no telling then — and always on Linux,
/// which needs no cable.
#[must_use]
pub fn cable_missing() -> bool {
    #[cfg(windows)]
    {
        crossfx_audio::InstalledCables::read().is_ok_and(|cables| !cables.cable)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether `name`, a device's in the Sound settings, is a virtual cable's by the name alone
/// (`crossfx_audio::is_cable_name`): what the settings still say of a cable that is not listed.
/// Always `false` on Linux, which has none.
#[must_use]
pub fn is_cable_name(name: &str) -> bool {
    #[cfg(windows)]
    {
        crossfx_audio::is_cable_name(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

/// Whether [`open_device_page`] opens the device's own page, as Windows 11 has one, and not the
/// list of devices.
#[must_use]
pub fn device_has_its_own_page() -> bool {
    #[cfg(windows)]
    {
        crate::win::shell::device_has_its_own_page()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Open Windows' settings at the device with the endpoint ID `id`, where its slider, its mute and
/// its effects are: its own page, or the list of devices where Windows has no such page. Nothing is
/// changed. Linux has nothing of the kind, and never asks.
///
/// # Errors
///
/// A sentence for the log: neither could be opened.
pub fn open_device_page(id: &str, direction: crossfx_core::DeviceDirection) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win::shell::open_device_page(id, direction)
    }
    #[cfg(not(windows))]
    {
        let _ = (id, direction);
        Err("there is no such page here".to_owned())
    }
}

/// Show the directory `dir` in the user's file manager: `File::revealToUser()`
/// (`FxPresetExportDialog.cpp:196`).
///
/// On Linux the portal route (`org.freedesktop.portal.OpenURI.OpenDirectory`) needs a D-Bus call
/// this crate does not make, so this is the fallback `docs/spec/06-dialogs.md` §9.3 names:
/// `xdg-open <dir>`, which dispatches to the user's own file manager rather than a hardcoded one.
/// On Windows the shell opens a directory in Explorer — and would run a program given its path,
/// so it is given nothing that is not a directory.
///
/// # Errors
///
/// A sentence for the log: the directory could not be shown.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        spawn_xdg_open(dir.as_os_str())
    }
    #[cfg(windows)]
    {
        if !dir.is_dir() {
            return Err(format!("{} is not a directory", dir.display()));
        }
        crate::win::shell::open_folder(dir)
    }
}

/// The file every package installs CrossFX's third-party notices in (`tests/third_party_notices.rs`
/// writes it): the licences of the crates CrossFX is built from. The Debian package keeps it gzipped.
const THIRD_PARTY_NOTICES: &str = "THIRD-PARTY-NOTICES.txt";

/// The first of `candidates` that holds the third-party notices, plain or gzipped.
fn notices_dir_in(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|dir| {
            dir.join(THIRD_PARTY_NOTICES).is_file()
                || dir.join(format!("{THIRD_PARTY_NOTICES}.gz")).is_file()
        })
        .cloned()
}

/// The folder that holds the third-party notices this copy of CrossFX was installed with, for
/// Settings > Help > Third-party notices to show (the driver design §4.1). On Windows it is the
/// folder of `crossfx.exe`, which holds the licences, and `drivers\fxvad` with the FxSound
/// driver's where the installer carried it. On Linux it is the documentation folder of the package:
/// beside the program's own prefix, or where the distributions' packages put it. `None` for a copy
/// that was not installed with them, such as a build in a source tree.
#[must_use]
pub fn notices_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    #[cfg(windows)]
    let candidates = vec![folder.to_path_buf()];
    #[cfg(not(windows))]
    let candidates = {
        let mut candidates = Vec::new();
        if let Some(prefix) = folder.parent() {
            candidates.push(prefix.join("share/doc/crossfx"));
        }
        candidates.extend(
            [
                "/usr/share/doc/crossfx",
                "/usr/share/licenses/crossfx",
                "/usr/local/share/doc/crossfx",
            ]
            .map(PathBuf::from),
        );
        candidates
    };
    notices_dir_in(&candidates)
}

/// `xdg-open <target>`, spawned directly, never through a shell, and reaped on a helper thread so
/// that it never lingers as a zombie: nothing in CrossFX waits for children it does not know of,
/// and a dropped [`std::process::Child`] is not waited for.
///
/// Off CrossFX's own stdin, stdout and stderr, as a child of a GUI is: what `xdg-open` and the
/// browser it may start in the foreground have to say is no business of CrossFX's terminal or
/// journal. What it came to is: an exit other than success is logged once it is known. On the
/// generic path, with no desktop it recognises, `xdg-open` runs the browser in the foreground, so
/// the helper may wait as long as the browser runs; it holds nothing but the child.
#[cfg(target_os = "linux")]
fn spawn_xdg_open(target: &std::ffi::OsStr) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| err.to_string())?;
    let shown = target.to_string_lossy().into_owned();
    let reaper = std::thread::Builder::new()
        .name("crossfx-xdg-open".into())
        .spawn(move || match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => log::warn!("xdg-open {shown}: {status}"),
            Err(err) => log::warn!("xdg-open {shown}: {err}"),
        });
    // The target is on its way either way: the child that would not be reaped is no reason to say
    // it could not be opened.
    if let Err(err) = reaper {
        log::warn!("xdg-open was started, but nothing waits for it to end: {err}");
    }
    Ok(())
}

/// Whether CrossFX starts with the session.
///
/// Read live, as the original reads the registry (`FxController.cpp:2789-2812`), so that an entry
/// taken away by hand shows as unticked. On Linux: the XDG autostart entry exists and is neither
/// `Hidden=true` nor `X-GNOME-Autostart-enabled=false`, which is how a desktop's own autostart
/// editor disables one without deleting it.
/// On Windows: the `Run` value exists and Task Manager has not turned it off (`win::autostart`).
#[must_use]
pub fn autostart_enabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        dirs::config_dir().is_some_and(|config| autostart_enabled_in(&config))
    }
    #[cfg(windows)]
    {
        crate::win::autostart::enabled()
    }
}

/// Start CrossFX with the session, in the tray, or stop doing so: the XDG autostart entry on
/// Linux, the `Run` value on Windows. The original writes an `HKCU\…\Run` value; the XDG
/// equivalent is a `.desktop` file in `~/.config/autostart` (`docs/spec/07-startup-tray.md`).
///
/// # Errors
///
/// If the entry or the value cannot be written or removed.
pub fn set_autostart(enabled: bool) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let config =
            dirs::config_dir().ok_or_else(|| std::io::Error::other("no config directory"))?;
        set_autostart_entry_in(&config, enabled)
    }
    #[cfg(windows)]
    {
        crate::win::autostart::set(enabled)
    }
}

/// `--launch-on-startup`: `set` (which is [`set_autostart`]) asked for `on`, and the process's
/// exit status: 0, or 1 with the reason on standard error.
pub fn launch_on_startup(on: bool, set: impl FnOnce(bool) -> std::io::Result<()>) -> i32 {
    match set(on) {
        Ok(()) => 0,
        Err(err) => {
            print_report(
                "",
                &format!("crossfx: could not change the start-up entry: {err}"),
            );
            1
        }
    }
}

/// The XDG autostart entry "Launch on system startup" writes on Linux, byte for byte: CrossFX,
/// started in the tray. `packaging/crossfx-autostart.desktop` is this file as the packages ship it
/// for an example (`tests/linux_files.rs` holds the two equal), so it is defined on every system.
pub const AUTOSTART_ENTRY: &str = "[Desktop Entry]\n\
    Type=Application\n\
    Name=CrossFX\n\
    Comment=Start CrossFX minimised to the system tray on login\n\
    Exec=crossfx --hide\n\
    Icon=io.github.blackixxce12.CrossFX\n\
    Terminal=false\n\
    Categories=AudioVideo;Audio;\n\
    X-GNOME-Autostart-enabled=true\n";

/// `<config>/autostart/io.github.blackixxce12.CrossFX.desktop` — the XDG Autostart entry that
/// stands in for the original's `HKCU\…\CurrentVersion\Run` value (`FxController.cpp:2789-2812`),
/// under `config`, the user's `~/.config`. It is named after the desktop id
/// ([`crossfx_core::identity::APP_ID`]), as GNOME Tweaks and KDE's Autostart page name the copies
/// they make, so that CrossFX and the desktop share one file.
#[cfg(any(target_os = "linux", test))]
fn autostart_path_in(config: &Path) -> std::path::PathBuf {
    config
        .join("autostart")
        .join(format!("{}.desktop", crossfx_core::identity::APP_ID))
}

/// Whether the entry under `config` starts CrossFX: it is there, and neither `Hidden=true` nor
/// `X-GNOME-Autostart-enabled=false`, the two ways a desktop's autostart editor turns an entry
/// off without deleting it (GNOME's "Startup Applications" flips the second key, which
/// [`AUTOSTART_ENTRY`] itself carries). Of a repeated key the last line counts, as in a key file.
#[cfg(any(target_os = "linux", test))]
fn autostart_enabled_in(config: &Path) -> bool {
    std::fs::read_to_string(autostart_path_in(config)).is_ok_and(|text| {
        let gnome_off = text
            .lines()
            .rev()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == "X-GNOME-Autostart-enabled")
            .is_some_and(|(_, value)| value.trim().eq_ignore_ascii_case("false"));
        !gnome_off && !text.lines().any(|line| line.trim() == "Hidden=true")
    })
}

/// Write [`AUTOSTART_ENTRY`] under `config`, or remove it.
#[cfg(any(target_os = "linux", test))]
fn set_autostart_entry_in(config: &Path, enabled: bool) -> std::io::Result<()> {
    let path = autostart_path_in(config);
    if !enabled {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    std::fs::create_dir_all(config.join("autostart"))?;
    std::fs::write(&path, AUTOSTART_ENTRY)
}

/// The desktop's language, where the interface's "the system's language" reads it: on Windows the
/// first of the user's preferred languages that has a table (Windows' rule for apps), put in
/// `LANG` for this process unless `LC_ALL`, `LC_MESSAGES` or `LANG` says otherwise already
/// (`win::language`). A no-op on Linux, whose session says it in those itself. First thing in
/// `main`, before anything reads them.
pub fn adopt_desktop_language() {
    #[cfg(windows)]
    crate::win::language::adopt_preferred_language();
}

/// Attach to the console of the process that started this one, when there is one: a release
/// build on Windows is a GUI program, which gets no console of its own, so `crossfx --status`,
/// `--help` and `--version` typed in a terminal would print nowhere without it. What was
/// redirected in cmd.exe stays where it was sent: `crossfx --status --json > status.json`,
/// `crossfx --watch | findstr preset`. Windows PowerShell 5.1 leaves a file after `>` empty for
/// any GUI program; there, `crossfx --status --json | Out-File status.json` writes it. A no-op where there is no parent console — CrossFX started from the Start
/// menu — and on Linux, where a program always has the terminal it was started from.
pub fn attach_parent_console() {
    #[cfg(windows)]
    crate::win::session::attach_parent_console();
}

/// Let go of the terminal [`attach_parent_console`] borrowed, once this process is the running
/// CrossFX and before its engine starts. The shell did not wait for a GUI program, so the
/// terminal is the next command's: a Ctrl+C typed there — for an `crossfx --watch`, say — and the
/// terminal closing must not end the CrossFX that happened to be started from it, as they do not
/// end a job sent to the background on Linux; and a process attached to a console is ended by
/// either, which in the middle of the engine's start would leave the default device on CrossFX's
/// own. What the start has to say after that goes through [`on_the_terminal`]. A no-op on Linux,
/// and for a console CrossFX has of its own, the debug build's, whose Ctrl+C is the tray's Exit.
///
/// On Windows a standard output or error that is a pipe is relayed from here on, so that a
/// reader of it going away — `crossfx 2>&1 | findstr preset` with the `findstr` ended — fails
/// no write of CrossFX's, which would end it with the default device still on the virtual cable
/// (`win::session::Relays`). The [`Streams`] returned keep the relays: dropped last, as the way
/// out ends, they pass on what is left.
pub fn release_terminal() -> Streams {
    Streams {
        #[cfg(windows)]
        _relays: crate::win::session::release_borrowed_console(),
    }
}

/// What [`release_terminal`] leaves standing for as long as CrossFX runs: on Windows, the relays
/// of its standard output and error when they are pipes; nothing on Linux.
#[must_use = "the standard streams are put back when this is dropped"]
pub struct Streams {
    #[cfg(windows)]
    _relays: crate::win::session::Relays,
}

/// Print what the start has to say once [`release_terminal`] has let go of the terminal — the
/// report of the options CrossFX was started with, `stdout` for the standard output and `stderr`
/// for the standard error, each unless it is empty — where it was typed, or where the stream was
/// redirected to. On Windows the terminal is borrowed again for as long as the printing takes, and
/// only when there is something to print on a stream that was the terminal's — a stream
/// redirected to a file, a pipe or `NUL` gets its share where it was sent: Ctrl+C typed there
/// while the report is printed stays the next command's, but one at the moment the terminal is
/// attached again or let go of, or the terminal closing meanwhile, ends CrossFX (`win::session`).
/// On Linux, whose CrossFX always has the terminal it was started from, and for a console of
/// CrossFX's own, the report is just printed. A stream that cannot be written to — a pipe whose
/// reader has gone — costs its own line, and neither the other's nor the CrossFX that is running.
pub fn on_the_terminal(stdout: &str, stderr: &str) {
    #[cfg(windows)]
    crate::win::session::on_the_terminal(stdout, stderr);
    #[cfg(not(windows))]
    print_report(stdout, stderr);
}

/// `stdout` on the standard output and `stderr` on the standard error, a line each, and neither
/// when it is empty: how CrossFX prints a report of its own (`write_report`).
pub(crate) fn print_report(stdout: &str, stderr: &str) {
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    write_report(&mut out, &mut err, stdout, stderr);
}

/// `stdout` and a newline on `out`, `stderr` and a newline on `err`, and nothing for an empty
/// one: [`print_report`] on the standard output and error, and the tests' on buffers of their
/// own. A stream that cannot be written to is a log line and nothing more: the report is printed
/// by a running CrossFX, its engine started, and `println!` would have ended it — a release build
/// aborts on a panic — and with it the hand-back of the default device, for a pipe whose reader
/// had gone.
fn write_report(out: &mut impl Write, err: &mut impl Write, stdout: &str, stderr: &str) {
    for (stream, text, name) in [
        (out as &mut dyn Write, stdout, "output"),
        (err as &mut dyn Write, stderr, "error"),
    ] {
        if !text.is_empty()
            && let Err(e) = writeln!(stream, "{text}")
        {
            log::warn!("the report could not be printed on the standard {name}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entry starts CrossFX in the tray under CrossFX's names: the binary, the product's name
    /// and the application id the icon is installed under.
    #[test]
    fn the_autostart_entry_starts_crossfx_in_the_tray_under_its_own_names() {
        use crossfx_core::identity::{APP_ID, BINARY, PRODUCT};
        let lines: Vec<&str> = AUTOSTART_ENTRY.lines().collect();
        assert_eq!(lines.first(), Some(&"[Desktop Entry]"));
        for wanted in [
            format!("Name={PRODUCT}"),
            format!("Comment=Start {PRODUCT} minimised to the system tray on login"),
            format!("Exec={BINARY} --hide"),
            format!("Icon={APP_ID}"),
        ] {
            assert!(
                lines.contains(&wanted.as_str()),
                "{wanted:?} in\n{AUTOSTART_ENTRY}"
            );
        }
        assert!(AUTOSTART_ENTRY.ends_with('\n'));
        assert!(!AUTOSTART_ENTRY.to_lowercase().contains("fxsound"));
    }

    /// "Launch on system startup", in a configuration folder of the test's own: ticking writes
    /// exactly [`AUTOSTART_ENTRY`] under the desktop id's name, and nothing else, and unticking
    /// takes it away again.
    #[test]
    fn ticking_writes_the_autostart_entry_under_the_desktop_id_and_unticking_removes_it() {
        let config = tempfile::tempdir().expect("temp dir");
        let folder = config.path().join("autostart");
        let entry = folder.join("io.github.blackixxce12.CrossFX.desktop");
        assert_eq!(autostart_path_in(config.path()), entry);
        assert!(!autostart_enabled_in(config.path()));

        set_autostart_entry_in(config.path(), true).expect("tick");
        assert_eq!(
            std::fs::read_to_string(&entry).expect("the entry"),
            AUTOSTART_ENTRY
        );
        let names: Vec<String> = std::fs::read_dir(&folder)
            .expect("the autostart folder")
            .map(|item| {
                item.expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["io.github.blackixxce12.CrossFX.desktop"]);
        assert!(autostart_enabled_in(config.path()));

        set_autostart_entry_in(config.path(), false).expect("untick");
        assert!(!entry.exists());
        assert!(!autostart_enabled_in(config.path()));
        set_autostart_entry_in(config.path(), false).expect("again: a no-op");
    }

    /// `--launch-on-startup` asks for exactly what its value says, once, and its exit status says
    /// whether that was done. The setter is a fake: no test touches the user's own entry.
    #[test]
    fn launch_on_startup_asks_for_what_it_was_given_and_says_whether_it_was_done() {
        for on in [true, false] {
            let mut asked = Vec::new();
            let status = launch_on_startup(on, |wanted| {
                asked.push(wanted);
                Ok(())
            });
            assert_eq!((status, asked), (0, vec![on]));
        }
        let refused = launch_on_startup(true, |_| Err(std::io::Error::other("refused")));
        assert_eq!(refused, 1);
    }

    /// A desktop's autostart editor turns an entry off by writing `Hidden=true` into it rather
    /// than deleting it: the box then reads unticked, and ticking it writes the entry afresh.
    #[test]
    fn an_autostart_entry_a_desktop_turned_off_reads_as_unticked() {
        let config = tempfile::tempdir().expect("temp dir");
        set_autostart_entry_in(config.path(), true).expect("tick");
        let entry = autostart_path_in(config.path());
        std::fs::write(&entry, format!("{AUTOSTART_ENTRY}Hidden=true\n")).expect("turned off");
        assert!(!autostart_enabled_in(config.path()));

        set_autostart_entry_in(config.path(), true).expect("tick again");
        assert!(autostart_enabled_in(config.path()));
        assert_eq!(
            std::fs::read_to_string(&entry).expect("the entry"),
            AUTOSTART_ENTRY
        );
    }

    /// GNOME's "Startup Applications" turns an entry off by rewriting the
    /// `X-GNOME-Autostart-enabled` key [`AUTOSTART_ENTRY`] carries to `false`, and gnome-session then
    /// skips it: the box must read unticked, and ticking it writes the entry afresh. Only that key
    /// with that value counts: a comment, another key, or the key's last line saying `true` do not.
    #[test]
    fn an_entry_gnome_startup_applications_switched_off_reads_as_unticked() {
        let config = tempfile::tempdir().expect("temp dir");
        set_autostart_entry_in(config.path(), true).expect("tick");
        let entry = autostart_path_in(config.path());
        let on = "X-GNOME-Autostart-enabled=true\n";
        assert!(AUTOSTART_ENTRY.ends_with(on));

        let with = |tail: &str| {
            let text = AUTOSTART_ENTRY.replace(on, tail);
            assert_ne!(text, AUTOSTART_ENTRY, "{tail:?} replaced nothing");
            std::fs::write(&entry, text).expect("write the entry");
            autostart_enabled_in(config.path())
        };
        for off in [
            "X-GNOME-Autostart-enabled=false\n",
            "X-GNOME-Autostart-enabled=false",
            "  X-GNOME-Autostart-enabled = false  \n",
            "X-GNOME-Autostart-enabled=False\n",
            "X-GNOME-Autostart-enabled=true\nX-GNOME-Autostart-enabled=false\n",
        ] {
            assert!(!with(off), "{off:?} is off");
        }
        for still_on in [
            "X-GNOME-Autostart-enabled=false\nX-GNOME-Autostart-enabled=true\n",
            "#X-GNOME-Autostart-enabled=false\nX-GNOME-Autostart-enabled=true\n",
            "X-GNOME-Autostart-enabled=true\nX-GNOME-Autostart-Delay=false\n",
            "X-GNOME-Autostart-enabled=true\nComment[de]=false\n",
        ] {
            assert!(with(still_on), "{still_on:?} is on");
        }

        assert!(!with("X-GNOME-Autostart-enabled=false\n"));
        set_autostart_entry_in(config.path(), true).expect("tick again");
        assert!(autostart_enabled_in(config.path()));
        assert_eq!(
            std::fs::read_to_string(&entry).expect("the entry"),
            AUTOSTART_ENTRY
        );
    }

    #[test]
    fn a_link_that_is_not_http_is_refused_rather_than_handed_to_the_desktop() {
        for url in [
            "file:///etc/passwd",
            "x-scheme-handler/evil",
            r"C:\Windows\System32\calc.exe",
            "",
        ] {
            assert!(open_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_report_is_each_string_and_a_newline_on_its_own_stream_and_nothing_for_an_empty_one() {
        for (stdout, stderr, out_wanted, err_wanted) in [
            ("power on", "a note", "power on\n", "a note\n"),
            ("power on", "", "power on\n", ""),
            ("", "no preset Gamng", "", "no preset Gamng\n"),
            ("", "", "", ""),
            ("preset Rock\npower on", "", "preset Rock\npower on\n", ""),
        ] {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            write_report(&mut out, &mut err, stdout, stderr);
            assert_eq!(out, out_wanted.as_bytes(), "{stdout:?} {stderr:?}");
            assert_eq!(err, err_wanted.as_bytes(), "{stdout:?} {stderr:?}");
        }
    }

    #[test]
    fn a_stream_that_cannot_be_written_to_costs_its_own_line_and_nothing_else() {
        /// A pipe whose reader has gone.
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut err = Vec::new();
        write_report(&mut Gone, &mut err, "status power=true", "a note");
        assert_eq!(err, b"a note\n");
        let mut out = Vec::new();
        write_report(&mut out, &mut Gone, "status power=true", "a note");
        assert_eq!(out, b"status power=true\n");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_that_is_not_a_directory_is_never_handed_to_the_shell() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("crossfx.exe");
        std::fs::write(&file, b"").expect("write");
        assert!(open_folder(&file).is_err(), "a file would be run");
        assert!(open_folder(&dir.path().join("missing")).is_err());
    }

    /// The folder Settings > Help > Third-party notices shows is the first one that holds the
    /// notices: the plain file, or the gzipped one the Debian package installs; a folder with
    /// neither is passed over, and so is a directory that is called the file.
    #[test]
    fn the_notices_folder_is_the_first_candidate_that_holds_the_notices() {
        let root = tempfile::tempdir().expect("temp dir");
        let empty = root.path().join("empty");
        let plain = root.path().join("plain");
        let gzipped = root.path().join("gzipped");
        let imposter = root.path().join("imposter");
        for dir in [&empty, &plain, &gzipped, &imposter] {
            std::fs::create_dir(dir).expect("dir");
        }
        std::fs::write(plain.join(THIRD_PARTY_NOTICES), b"notices").expect("write");
        std::fs::write(
            gzipped.join(format!("{THIRD_PARTY_NOTICES}.gz")),
            b"notices",
        )
        .expect("write");
        std::fs::create_dir(imposter.join(THIRD_PARTY_NOTICES)).expect("dir");
        let missing = root.path().join("missing");

        assert_eq!(notices_dir_in(&[]), None);
        assert_eq!(
            notices_dir_in(&[missing.clone(), empty.clone(), imposter.clone()]),
            None
        );
        assert_eq!(
            notices_dir_in(&[
                missing.clone(),
                empty.clone(),
                plain.clone(),
                gzipped.clone()
            ]),
            Some(plain.clone())
        );
        assert_eq!(
            notices_dir_in(&[imposter, gzipped.clone(), plain]),
            Some(gzipped)
        );
    }

    /// A copy that was not installed — this test binary, in a `target` folder — has no notices
    /// beside it, so the link says so and shows no folder. (Windows only: on Linux the folders of
    /// the distributions' packages are looked at, and a machine may have CrossFX installed.)
    #[cfg(windows)]
    #[test]
    fn a_copy_that_is_not_installed_has_no_notices_folder() {
        assert_eq!(notices_dir(), None);
    }
}
