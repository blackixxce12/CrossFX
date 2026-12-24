//! End-to-end checks of the built `crossfx --mcp` process over redirected stdio: it must answer
//! the handshake and tool list, keep stdout pure JSON-RPC, exit cleanly at end of input, and
//! refuse to mix `--mcp` with other options. It never needs a running CrossFX for these calls.

use crossfx_app::ipc::{self, Instance};
use crossfx_app::mcp::bridge;
use crossfx_app::mcp::{McpOp, McpResult};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn crossfx() -> Command {
    Command::new(env!("CARGO_BIN_EXE_crossfx"))
}

fn init_text() -> String {
    [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "crossfx-test", "version": "1"}}}).to_string(),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
    ]
    .join("\n")
        + "\n"
}

fn parse_output(bytes: &[u8]) -> Vec<Value> {
    let text = String::from_utf8(bytes.to_vec()).expect("UTF-8 protocol output");
    text.lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("bad JSON line {line}: {e}"))
        })
        .collect()
}

/// Every regular file below `dir`, relative to it, sorted; symlinks and sockets are listed by
/// name too so a stray channel object cannot hide.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(relative);
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                walk(root, &path, out);
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

#[test]
fn the_binary_serves_initialize_tools_list_and_ping_then_exits_zero_at_eof() {
    let mut child = crossfx()
        .arg("--mcp")
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn crossfx --mcp");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "crossfx-test", "version": "1"}
            }})
        )
        .expect("write initialize");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .expect("write initialized");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        )
        .expect("write tools/list");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})
        )
        .expect("write ping");
    }
    drop(child.stdin.take());

    let stdout = child.stdout.take().expect("stdout");
    let lines: Vec<String> = BufReader::new(stdout)
        .lines()
        .collect::<Result<_, _>>()
        .expect("stdout lines");
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("crossfx --mcp did not exit after stdin closed");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
    }
    assert!(status.success(), "exit {status:?}, stderr: {stderr}");
    assert_eq!(
        lines.len(),
        3,
        "one answer per request, none for the notification: {lines:?}"
    );
    let values: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("each stdout line is JSON"))
        .collect();
    assert_eq!(values[0]["id"], 1);
    assert_eq!(values[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(values[0]["result"]["serverInfo"]["name"], "crossfx");
    assert_eq!(values[1]["id"], 2);
    let tools = values[1]["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 12);
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(
        names,
        [
            "get_status",
            "list_presets",
            "list_devices",
            "list_apps",
            "set_power",
            "select_preset",
            "select_output_device",
            "set_master_gain",
            "set_bass",
            "set_effects",
            "set_eq_band",
            "set_speed_mode",
        ]
    );
    assert_eq!(values[2], json!({"jsonrpc": "2.0", "id": 3, "result": {}}));
    assert!(stderr.is_empty(), "stderr should be quiet: {stderr}");
}

#[test]
fn mcp_is_exclusive_with_other_options_and_reports_clap_error_exit_two() {
    let output = crossfx()
        .args(["--mcp", "--preset=Rock"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run crossfx --mcp --preset=Rock");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        output.stdout.is_empty(),
        "no protocol output on a CLI error"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.is_empty(), "clap prints the reason on stderr");
}

#[test]
fn help_with_mcp_still_prints_the_documented_flag() {
    let output = crossfx()
        .args(["--mcp", "--help"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run crossfx --mcp --help");
    assert!(
        output.status.success(),
        "status {:?}, stderr {:?}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--mcp"), "help mentions --mcp: {stdout}");
    assert!(
        stdout.contains("no network port") || stdout.contains("control channel"),
        "help describes --mcp: {stdout}"
    );
}

#[test]
fn the_bridge_starts_without_taking_the_lock_creating_a_channel_or_touching_settings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cwd = dir.path().join("cwd");
    std::fs::create_dir_all(&cwd).expect("cwd");
    const DECOY: &str = "this is not valid toml [[[\n";
    #[cfg(unix)]
    {
        let runtime = dir.path().join("runtime");
        let crossfx_dir = runtime.join("crossfx");
        std::fs::create_dir_all(&crossfx_dir).expect("runtime dir");
        // A pre-held lock: if `--mcp` tried to become a single instance it would find a
        // Secondary instead of serving stdio. Its bytes must stay as the test wrote them.
        let lock_path = crossfx_dir.join(ipc::LOCK_NAME);
        let mut lock = std::fs::File::create(&lock_path).expect("lock file");
        lock.write_all(b"pre-held by test\n").expect("lock marker");
        lock.try_lock().expect("pre-held lock");
        let before_runtime = tree(&runtime);
        // The decoy sits at the real config path for this HOME: the bridge must neither read it
        // (it would fail or move it aside) nor write anything beside it.
        let home = dir.path().join("home");
        let config_dir = home.join(".config").join("crossfx");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        let settings_path = config_dir.join("settings.toml");
        std::fs::write(&settings_path, DECOY).expect("decoy settings");
        let before_home = tree(&home);
        let mut cmd = crossfx();
        cmd.arg("--mcp")
            .current_dir(&cwd)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME");
        let output = run_with_input(
            cmd,
            &(init_text() + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n"),
        );
        assert!(output.status.success(), "{output:?}");
        let lines = parse_output(&output.stdout);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[1]["result"], json!({}));
        assert_eq!(
            tree(&runtime),
            before_runtime,
            "the bridge must not create a socket or touch the lock directory"
        );
        assert_eq!(
            std::fs::read(&lock_path).expect("lock file still there"),
            b"pre-held by test\n",
            "the bridge must not rewrite the lock file"
        );
        assert_eq!(
            tree(&home),
            before_home,
            "the bridge must not touch the real config path"
        );
        assert_eq!(
            std::fs::read(&settings_path).expect("settings still there"),
            DECOY.as_bytes(),
            "the decoy settings file must be untouched"
        );
        assert!(tree(&cwd).is_empty(), "the cwd stays untouched");
        drop(lock);
    }
    #[cfg(windows)]
    {
        // Use the real settings path. If it exists (a machine with CrossFX configured), leave it
        // alone and check it stays byte-for-byte the same; otherwise put a decoy there and remove
        // it again while unwinding or at the end.
        struct DecoyAt(Option<PathBuf>, Option<PathBuf>);
        impl Drop for DecoyAt {
            fn drop(&mut self) {
                if let Some(file) = self.0.take() {
                    let _ = std::fs::remove_file(file);
                }
                if let Some(dir) = self.1.take() {
                    let _ = std::fs::remove_dir(dir);
                }
            }
        }
        let config = crossfx_core::Settings::config_path();
        let created_file = !config.exists();
        let created_dir = config.parent().is_some_and(|parent| !parent.exists());
        let _cleanup = if created_file {
            let parent = config.parent().expect("config parent");
            std::fs::create_dir_all(parent).expect("config dir");
            std::fs::write(&config, DECOY).expect("decoy settings");
            DecoyAt(
                Some(config.clone()),
                created_dir.then(|| config.parent().unwrap().to_path_buf()),
            )
        } else {
            DecoyAt(None, None)
        };
        let before = std::fs::read(&config).expect("settings file");
        let mut cmd = crossfx();
        cmd.arg("--mcp")
            .current_dir(&cwd)
            .env("APPDATA", dir.path().join("appdata"))
            .env("LOCALAPPDATA", dir.path().join("localappdata"))
            .env("USERPROFILE", dir.path().join("profile"));
        let output = run_with_input(
            cmd,
            &(init_text() + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n"),
        );
        assert!(output.status.success(), "{output:?}");
        let lines = parse_output(&output.stdout);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[1]["result"], json!({}));
        assert_eq!(
            std::fs::read(&config).expect("settings file after"),
            before,
            "the bridge must not touch the settings file at the real config path"
        );
        assert!(tree(&cwd).is_empty(), "the cwd stays untouched");
    }
}

fn run_with_input(mut cmd: Command, input: &str) -> std::process::Output {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn crossfx --mcp");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("write input");
    }
    drop(child.stdin.take());
    child.wait_with_output().expect("wait for crossfx --mcp")
}

#[test]
fn bridge_serve_io_forwards_a_tools_call_over_an_isolated_real_primary() {
    let dir = tempfile::tempdir().expect("temp dir");
    let Instance::Primary(listener) = Instance::acquire_in(dir.path()).expect("acquire") else {
        panic!("expected to be primary");
    };
    let server = listener.serve().expect("serve");
    let socket = server.path().to_path_buf();
    let input = init_text()
        + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
    let client = std::thread::spawn(move || {
        let mut output = Vec::new();
        let mut reader = Cursor::new(input.into_bytes());
        let mut call = |op: &McpOp| -> io::Result<ipc::Response> {
            ipc::mcp_call(&socket, op, Duration::from_secs(5))
        };
        let code = bridge::serve_io(&mut reader, &mut output, "1.2.0", &mut call);
        (code, output)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let forwarded = loop {
        if let Some(forwarded) = server.try_recv() {
            break forwarded;
        }
        assert!(Instant::now() < deadline, "the primary received no frame");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(forwarded.mcp_op(), Some(&McpOp::GetStatus));
    forwarded.respond_mcp(McpResult::ok(json!({"power": true, "version": "1.2.0"})));
    let (code, output) = client.join().expect("bridge thread");
    assert_eq!(code, 0);
    let lines = parse_output(&output);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["result"]["isError"], false);
    assert_eq!(
        lines[1]["result"]["structuredContent"],
        json!({"power": true, "version": "1.2.0"})
    );
}

fn serve_old_primary<S: Read + Write>(mut stream: S) {
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read old request");
    drop(reader);
    let response =
        ipc::Response::failed("CrossFX speaks control protocol v1, the caller speaks v2");
    let mut text = serde_json::to_string(&response).expect("serialise old reply");
    text.push('\n');
    stream.write_all(text.as_bytes()).expect("write old reply");
    stream.flush().expect("flush old reply");
}

#[cfg(unix)]
fn fake_old_primary(dir: &Path) -> (PathBuf, std::thread::JoinHandle<()>) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .expect("private test directory");
    let socket = dir.join("old-primary.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind old socket");
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept old caller");
        serve_old_primary(stream);
    });
    (socket, handle)
}

#[cfg(windows)]
fn fake_old_primary(dir: &Path) -> (PathBuf, std::thread::JoinHandle<()>) {
    let socket = crossfx_app::win::pipe::path_in(dir).expect("pipe path");
    let listener = crossfx_app::win::pipe::PipeListener::bind(&socket).expect("bind old pipe");
    let handle = std::thread::spawn(move || {
        let (stream, ()) = listener.accept().expect("accept old caller");
        serve_old_primary(stream);
    });
    (socket, handle)
}

#[test]
fn a_real_local_older_primary_answers_with_the_update_needed_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (socket, server) = fake_old_primary(dir.path());
    let input = init_text()
        + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
    let mut output = Vec::new();
    let mut reader = Cursor::new(input.into_bytes());
    let mut call = |op: &McpOp| -> io::Result<ipc::Response> {
        ipc::mcp_call(&socket, op, Duration::from_secs(5))
    };
    let code = bridge::serve_io(&mut reader, &mut output, "1.2.0", &mut call);
    server.join().expect("old primary thread");
    assert_eq!(code, 0);
    let lines = parse_output(&output);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["result"]["isError"], true);
    let error = &lines[1]["result"]["structuredContent"]["error"];
    assert_eq!(error["code"], "internal");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("older than this bridge"),
        "{error}"
    );
}
