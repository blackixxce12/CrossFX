//! The threaded server (design §8.1, "server"). Every server here binds port 0 or a port another
//! test socket holds, never the real candidates: a CrossFX may be running on this machine.

use std::io::{Read as _, Write as _};
use std::sync::Barrier;

use super::*;

#[test]
fn the_last_port_leads_and_every_candidate_comes_once() {
    assert_eq!(port_order(None), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(27463)), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(23463)), [23463, 27463, 21463, 25463]);
    assert_eq!(port_order(Some(25463)), [25463, 27463, 21463, 23463]);
    // A port that is not a candidate is ignored: the scripts would never search it.
    assert_eq!(port_order(Some(8080)), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(0)), [27463, 21463, 23463, 25463]);
}

type Events = Arc<Mutex<Vec<BrowserEvent>>>;

fn setup(ports: Vec<u16>) -> (ServerConfig, Events) {
    let events: Events = Arc::default();
    let sink = Arc::clone(&events);
    let config = ServerConfig {
        ports,
        file: BrowserFile::new().unwrap(),
        file_path: None,
        file_origin: Origin::Created,
        scriptcat: managers::SCRIPTCAT_STATUS,
        stop_grace: Duration::from_millis(400),
        rate_limit: RATE_LIMIT,
        notify: Arc::new(move |event| sink.lock().unwrap().push(event)),
    };
    (config, events)
}

fn start() -> (Server, String, Events) {
    let (config, events) = setup(vec![0]);
    let key = config.file.secrets().key().to_owned();
    (Server::start(config).unwrap(), key, events)
}

/// One raw request; the status, the head and the body. The server closes every connection.
fn send(addr: SocketAddr, raw: &str) -> std::io::Result<(u16, String, Vec<u8>)> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(raw.as_bytes())?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer)?;
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("no head"))?;
    let head = String::from_utf8_lossy(&answer[..split]).into_owned();
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    Ok((status, head, answer[split + 4..].to_vec()))
}

fn get(addr: SocketAddr, target: &str, key: Option<&str>) -> (u16, String, Vec<u8>) {
    let key = key.map_or(String::new(), |key| format!("X-CrossFX-Key: {key}\r\n"));
    send(
        addr,
        &format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n{key}\r\n"),
    )
    .unwrap()
}

#[test]
fn the_server_listens_on_loopback_only_and_answers_with_the_proof() {
    let (config, _) = setup(vec![0]);
    let proof = config.file.secrets().proof().to_owned();
    let key = config.file.secrets().key().to_owned();
    let server = Server::start(config).unwrap();
    let addr = server.addr();
    assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert!(!PORT_CANDIDATES.contains(&addr.port()));
    let (status, head, body) = get(addr, "/v1/hello?c=a&s=1", Some(&key));
    assert_eq!(status, 200);
    assert!(head.contains(&format!("X-CrossFX-Proof: {proof}")));
    assert!(head.contains("Connection: close"));
    assert!(head.contains("Cache-Control: no-store"));
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["app"], "CrossFX");
    // A wrong key: the empty 404 of an unknown path.
    let (status, head, body) = get(addr, "/v1/hello", Some("0123"));
    assert_eq!((status, body.len()), (404, 0));
    assert!(!head.contains("X-CrossFX-Proof"));
    // A preflight: 405, no CORS.
    let (status, head, _) = send(
        addr,
        &format!(
            "OPTIONS /v1/state HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\n\r\n"
        ),
    )
    .unwrap();
    assert_eq!(status, 405);
    assert!(!head.to_ascii_lowercase().contains("access-control"));
    let status = server.status();
    assert_eq!(status.listening, Some(addr.to_string()));
    assert!(status.key && !status.preferred_port_taken);
    // This process's own connections were all proven this user's, on Windows as on Linux
    // (review finding pa1): none refused; both counters in the status object, the new one last.
    assert_eq!((status.other_users, status.unidentified_clients), (0, 0));
    let json = serde_json::to_string(&status).unwrap();
    let (other, unidentified) = (
        json.find(r#""other_users":0"#).expect("other_users"),
        json.find(r#""unidentified_clients":0"#)
            .expect("unidentified_clients"),
    );
    assert!(other < unidentified && json.ends_with(r#""unidentified_clients":0}"#));
    assert_eq!(server.port_notice(&|key: &str| key.to_owned()), None);
    server.stop();
}

#[test]
fn a_held_port_is_skipped_and_said() {
    let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap().port();
    let (config, _) = setup(vec![held, 0]);
    let server = Server::start(config).unwrap();
    assert_ne!(server.addr().port(), held);
    assert!(server.preferred_port_taken());
    assert!(server.status().preferred_port_taken);
    let english = |key: &str| key.to_owned();
    assert_eq!(
        server.port_notice(&english),
        Some(format!(
            "Port {held} is in use by another program. CrossFX is running on port {}.",
            server.addr().port()
        ))
    );
    server.stop();
    // Every port held: not listening.
    let (config, _) = setup(vec![held]);
    assert!(matches!(Server::start(config), Err(StartError::PortsBusy)));
    drop(holder);
}

#[test]
fn the_same_port_binds_again_right_after_serving() {
    let (server, key, _) = start();
    let addr = server.addr();
    for _ in 0..5 {
        assert_eq!(get(addr, "/v1/hello", Some(&key)).0, 200);
    }
    server.stop();
    let (config, _) = setup(vec![addr.port()]);
    let again = Server::start(config).expect("the port is free again after a stop");
    assert_eq!(again.addr(), addr);
    again.stop();
}

#[test]
fn stopping_serves_normal_first_then_closes_the_port() {
    let (config, _) = setup(vec![0]);
    let key = config.file.secrets().key().to_owned();
    let server = Server::start(config).unwrap();
    let addr = server.addr();
    server.publish(Snapshot {
        mode: crossfx_core::SpeedMode::Slowed,
        rate: Some(0.85),
        reverb: None,
        crossfx_available: true,
        ..Snapshot::normal()
    });
    let state = |key: &str| {
        let (status, _, body) = get(addr, "/v1/state?c=f1&v=0", Some(key));
        assert_eq!(status, 200);
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let before = state(&key);
    assert_eq!(before["rate"], 0.85);
    let stopping = std::thread::spawn(move || server.stop());
    std::thread::sleep(Duration::from_millis(150));
    let during = state(&key);
    assert_eq!(during["mode"], "original");
    assert!(during["rate"].is_null());
    assert!(during["version"].as_u64() > before["version"].as_u64());
    stopping.join().unwrap();
    // The accepting thread woke and the port is closed.
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
}

#[test]
fn the_rate_limit_answers_503_with_retry_after() {
    let (mut config, _) = setup(vec![0]);
    config.rate_limit = (0.5, 3.0);
    let key = config.file.secrets().key().to_owned();
    let server = Server::start(config).unwrap();
    let addr = server.addr();
    let statuses: Vec<u16> = (0..5)
        .map(|_| get(addr, "/v1/hello", Some(&key)).0)
        .collect();
    assert_eq!(statuses, [200, 200, 200, 503, 503]);
    let (_, head, _) = get(addr, "/v1/hello", Some(&key));
    assert!(head.contains("Retry-After: 1"));
    assert!(!head.contains("X-CrossFX-Proof"));
    server.stop();
}

#[test]
fn a_flood_without_the_key_cannot_starve_the_scripts_requests() {
    // Review finding e20-1: a web page can reach the port from the user's own browser and send
    // requests without the key header (it cannot send that one cross-origin). They get their own
    // bucket: empty, it still leaves the script's.
    let (mut config, _) = setup(vec![0]);
    config.rate_limit = (0.5, 3.0);
    let key = config.file.secrets().key().to_owned();
    let server = Server::start(config).unwrap();
    let addr = server.addr();
    let flood: Vec<u16> = (0..6).map(|_| get(addr, "/", None).0).collect();
    assert_eq!(flood, [404, 404, 404, 503, 503, 503]);
    let (status, _, _) = get(addr, "/v1/hello", Some(&key));
    assert_eq!(status, 200);
    server.stop();
}

#[test]
fn a_flood_with_a_wrong_key_spends_the_scripts_bucket_not_the_others() {
    // The two buckets are apart the other way round too.
    let (mut config, _) = setup(vec![0]);
    config.rate_limit = (0.5, 3.0);
    let server = Server::start(config).unwrap();
    let addr = server.addr();
    let wrong: Vec<u16> = (0..4)
        .map(|_| get(addr, "/v1/hello", Some("wrong")).0)
        .collect();
    assert_eq!(wrong, [404, 404, 404, 503]);
    assert_eq!(get(addr, "/", None).0, 404);
    server.stop();
}

#[test]
fn a_slow_or_oversized_head_gets_no_service() {
    let (server, _, _) = start();
    let addr = server.addr();
    // Slow: half a head, then silence. The server closes after its 2 s deadline, unanswered.
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(b"GET /v1/hello HTTP/1.1\r\nHost: ")
        .unwrap();
    let started = Instant::now();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let waited = started.elapsed();
    assert!(answer.is_empty(), "{:?}", String::from_utf8_lossy(&answer));
    assert!(
        waited >= Duration::from_millis(1500) && waited < Duration::from_millis(4500),
        "{waited:?}"
    );
    // Oversized: 431.
    let huge = format!(
        "GET / HTTP/1.1\r\nHost: {addr}\r\nCookie: {}\r\n\r\n",
        "x".repeat(http::MAX_HEAD)
    );
    assert_eq!(send(addr, &huge).unwrap().0, 431);
    // A large cookie under the limit is ignored.
    let cookie = format!(
        "GET /favicon.ico HTTP/1.1\r\nHost: {addr}\r\nCookie: {}\r\n\r\n",
        "x".repeat(6000)
    );
    assert_eq!(send(addr, &cookie).unwrap().0, 404);
    server.stop();
}

#[test]
fn an_install_link_serves_its_page_and_script_and_opens_the_script_tab() {
    let (server, key, events) = start();
    let addr = server.addr();
    let url = server.new_nonce(NonceKind::Install).unwrap();
    assert!(server.has_live_nonce());
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .expect("a URL on the bound address")
        .to_owned();
    let (status, head, body) = get(addr, &path, None);
    assert_eq!(status, 200);
    assert!(head.contains("Content-Security-Policy: default-src 'none'; script-src 'self'"));
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("data-nonce-kind=\"install\"") && !html.contains(&key));
    let (status, _, _) = get(addr, &format!("{path}page.js"), None);
    assert_eq!(status, 200);
    let opened = events.lock().unwrap().clone();
    assert_eq!(
        opened,
        [BrowserEvent::OpenScript {
            url: format!("{url}crossfx.user.js")
        }]
    );
    // The script itself, filled on a worker's small stack.
    let (status, head, body) = get(addr, &format!("{path}crossfx.user.js"), None);
    assert_eq!(status, 200);
    assert!(head.contains("Content-Type: text/plain; charset=utf-8"));
    assert!(head.contains("X-Content-Type-Options: nosniff"));
    let script = String::from_utf8(body).unwrap();
    assert!(script.contains(&key) && !script.contains("{CONFIG}"));
    server.stop();
}

#[test]
fn exactly_one_worker_claims_each_housekeeping_round() {
    let housekeeping = Arc::new(Housekeeping::default());
    for round in 1..=20_u64 {
        let barrier = Arc::new(Barrier::new(WORKERS));
        let now = round * 250;
        let claims: usize = (0..WORKERS)
            .map(|_| {
                let housekeeping = Arc::clone(&housekeeping);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    usize::from(housekeeping.claim(now))
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum();
        assert_eq!(claims, 1, "round {round}");
    }
    // Not twice within 250 ms.
    assert!(!housekeeping.claim(5000 + 249));
    assert!(housekeeping.claim(5000 + 250));
}

#[test]
fn housekeeping_keeps_its_pace_under_continuous_load() {
    // Four workers each serve a poll every 40 ms of a fake clock, staggered, so no worker is
    // ever idle for 250 ms; each claims housekeeping after its request (fix r-11). The gate still
    // falls 1.5 s after the last report that needed it, within 250 ms and one request; clients
    // and nonces still expire; and one worker runs each round.
    use api::{Core, CoreSetup};
    let secrets = secrets::Secrets::generate().unwrap();
    let key = secrets.key().to_owned();
    let mut core = Core::new(CoreSetup {
        instance: "0123456789abcdef".to_owned(),
        secrets,
        port: 40_000,
        ports: port_order(None),
        scriptcat: managers::SCRIPTCAT_STATUS,
        sites: script::SiteLists::current(),
        script_seen: 0,
        last_seen_day: None,
    });
    let housekeeping = Housekeeping::default();
    let tuning = crossfx_core::reverb::HallTuning::DEFAULT;
    core.publish(
        Snapshot {
            mode: crossfx_core::SpeedMode::SlowedReverb,
            rate: Some(0.85),
            reverb: Some(ReverbParams::new(50, &tuning)),
            crossfx_available: true,
            ..Snapshot::normal()
        },
        0,
    );
    core.add_nonce(
        "00112233445566778899aabbccddeeff".to_owned(),
        NonceKind::Check,
        0,
    );
    let since = core.mode_since();
    let instance = core.instance().to_owned();
    let english = |key: &str| key.to_owned();
    let mut rounds = Vec::new();
    let mut fell_at = None;
    let last_need = 3000;
    let mut now = 0;
    while now < 12_000 + api::NONCE_LIFE_MS {
        let worker = (now / 10) % 4;
        // Frame "music" needs the reverb until `last_need`, then pauses; "feed" keeps polling.
        let (frame, p) = if worker == 0 && now <= last_need {
            ("music", 1)
        } else {
            ("feed", 0)
        };
        let head = format!(
            "GET /v1/state?c={frame}&v={since}&i={instance}&p={p}&r=0&q=0 HTTP/1.1\r\nHost: 127.0.0.1:40000\r\n\
             X-CrossFX-Key: {key}\r\n\r\n"
        );
        let request = http::parse(head.as_bytes()).unwrap();
        core.handle(
            &request,
            &api::Context {
                now_ms: now,
                day: 1,
                language: "en",
                tr: &english,
            },
        );
        if housekeeping.claim(now) {
            rounds.push(now);
            core.housekeep(now);
        }
        if fell_at.is_none() && now > last_need && !core.engaged() {
            fell_at = Some(now);
        }
        now += 10;
    }
    let fell_at = fell_at.expect("the gate fell");
    assert!(
        fell_at >= last_need + api::GATE_HOLD_MS
            && fell_at <= last_need + api::GATE_HOLD_MS + api::HOUSEKEEPING_MS + 10,
        "fell at {fell_at}"
    );
    for pair in rounds.windows(2) {
        let gap = pair[1] - pair[0];
        assert!((250..=260).contains(&gap), "gap {gap}");
    }
    assert!(!core.has_live_nonce(now), "the nonce expired");
    let status = core.status(now, 1);
    assert_eq!(
        status.frames, 1,
        "the paused music frame expired, the feed stays"
    );
}

#[test]
fn nothing_secret_is_in_the_servers_debug_output() {
    let (config, _) = setup(vec![0]);
    let secrets = config.file.secrets().clone();
    let server = Server::start(config).unwrap();
    let nonce = server.new_nonce(NonceKind::Link).unwrap();
    let debug = format!("{server:?}");
    for secret in [secrets.key(), secrets.proof(), secrets.events()] {
        assert!(!debug.contains(secret));
    }
    assert!(!debug.contains(nonce.trim_end_matches('/').rsplit('/').next().unwrap()));
    let status = serde_json::to_string(&server.status()).unwrap();
    for secret in [secrets.key(), secrets.proof(), secrets.events()] {
        assert!(!status.contains(secret));
    }
    server.stop();
}

/// The write deadline bounds the whole answer, not each call: a client that never reads a large
/// answer holds the writer no longer than the deadline (review finding pa8). Port 0 only.
#[test]
fn a_reader_that_never_reads_holds_the_writer_only_until_the_deadline() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut accepted, _) = listener.accept().unwrap();
    // Far more than any socket buffer takes without a read.
    let response = http::Response::with_body(200, "text/plain", vec![b'x'; 64 * 1024 * 1024]);
    let started = Instant::now();
    let complete = http::write_response_by(
        &mut accepted,
        &response,
        started + Duration::from_millis(400),
    );
    let took = started.elapsed();
    assert!(!complete, "nothing read it all");
    assert!(took < Duration::from_secs(2), "took {took:?}");
    drop(client);
    // A reader that reads gets all of it.
    let (tx, rx) = crossbeam_channel::bounded(1);
    let addr = listener.local_addr().unwrap();
    let reader = std::thread::spawn(move || {
        let mut client = TcpStream::connect(addr).unwrap();
        let mut all = Vec::new();
        client.read_to_end(&mut all).unwrap();
        tx.send(all.len()).unwrap();
    });
    let (mut accepted, _) = listener.accept().unwrap();
    let small = http::Response::with_body(200, "text/plain", vec![b'y'; 300 * 1024]);
    assert!(http::write_response_by(
        &mut accepted,
        &small,
        Instant::now() + Duration::from_secs(5)
    ));
    drop(accepted);
    reader.join().unwrap();
    assert!(rx.recv().unwrap() > 300 * 1024);
}

/// A connection that waited in the queue past the read deadline is not given a fresh 2 s: the
/// deadline runs from the accept (§2.2, pa8).
#[test]
fn the_read_deadline_runs_from_the_accept() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut accepted, _) = listener.accept().unwrap();
    let accepted_at = Instant::now() - http::READ_DEADLINE;
    let started = Instant::now();
    let read = http::read_head(&mut accepted, accepted_at + http::READ_DEADLINE);
    assert!(matches!(read, Err(http::ReadError::TimedOut)), "{read:?}");
    assert!(started.elapsed() < Duration::from_millis(200));
}

/// One full, valid request to a server that refuses its client: what came back (nothing, or a
/// reset — the server closes a connection whose request it never read), as bytes.
fn refused_answer(addr: SocketAddr, key: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    // The server may close before or while the request goes out: a refusal either way.
    let _ = stream.write_all(
        format!("GET /v1/hello?c=a&s=1 HTTP/1.1\r\nHost: {addr}\r\nX-CrossFX-Key: {key}\r\n\r\n")
            .as_bytes(),
    );
    let mut answer = Vec::new();
    match stream.read_to_end(&mut answer) {
        Ok(_) => {}
        Err(err) => assert!(
            matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ),
            "{err}"
        ),
    }
    answer
}

/// A client the peer check refuses gets not one byte back — not the proof, not an empty 404 —
/// and is counted where the status says (review finding v5-4): another OS user under
/// `other_users`, a client not proven this user's under `unidentified_clients`, its reason
/// logged. The same request from a client the check accepts gets the proof. Port 0 only.
///
/// Each server logs against a mask of its own, so what the mask holds is what this server's
/// `serve` logged — no other test's refusals (review finding v6-1).
#[test]
fn a_refused_client_gets_no_byte_and_is_counted() {
    type Check = fn(&TcpStream) -> peer::Peer;
    let cases: [(Check, (u64, u64), Option<peer::Unproven>); 3] = [
        (|_| peer::Peer::OtherUser, (2, 0), None),
        (
            |_| peer::Peer::Unproven(peer::Unproven::Token),
            (0, 2),
            Some(peer::Unproven::Token),
        ),
        (
            |_| peer::Peer::Unproven(peer::Unproven::Reused),
            (0, 2),
            Some(peer::Unproven::Reused),
        ),
    ];
    for (check, counts, reason) in cases {
        let (config, _) = setup(vec![0]);
        let key = config.file.secrets().key().to_owned();
        let logged: &'static AtomicU16 = Box::leak(Box::new(AtomicU16::new(0)));
        let server = Server::start_checked(config, check, logged).unwrap();
        let addr = server.addr();
        for _ in 0..2 {
            let answer = refused_answer(addr, &key);
            assert!(answer.is_empty(), "{:?}", String::from_utf8_lossy(&answer));
        }
        // The worker counts after it closed the connection: wait for it, briefly.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut status = server.status();
        while (status.other_users, status.unidentified_clients) != counts
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
            status = server.status();
        }
        assert_eq!((status.other_users, status.unidentified_clients), counts);
        let json = serde_json::to_string(&status).unwrap();
        assert!(
            json.contains(&format!(r#""other_users":{}"#, counts.0))
                && json.ends_with(&format!(r#""unidentified_clients":{}}}"#, counts.1)),
            "{json}"
        );
        // An unproven client's reason reached the log, once for its two refusals (`peer`'s own
        // test pins the line); a proven other user logs nothing.
        assert_eq!(
            logged.load(Ordering::Relaxed),
            reason.map_or(0, peer::Unproven::bit),
            "{reason:?}"
        );
        server.stop();
    }
    // The control: the same request, accepted, gets the proof.
    let (config, _) = setup(vec![0]);
    let (key, proof) = (
        config.file.secrets().key().to_owned(),
        config.file.secrets().proof().to_owned(),
    );
    let logged: &'static AtomicU16 = Box::leak(Box::new(AtomicU16::new(0)));
    let server = Server::start_checked(config, |_| peer::Peer::SameUser, logged).unwrap();
    let (status, head, _) = get(server.addr(), "/v1/hello?c=a&s=1", Some(&key));
    assert_eq!(status, 200);
    assert!(head.contains(&format!("X-CrossFX-Proof: {proof}")));
    let status = server.status();
    assert_eq!((status.other_users, status.unidentified_clients), (0, 0));
    assert_eq!(logged.load(Ordering::Relaxed), 0);
    server.stop();
}
