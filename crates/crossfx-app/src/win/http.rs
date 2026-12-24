//! One HTTPS GET through WinHTTP, for the update check ([`crate::updates`]) and the list of headphone
//! profiles ([`crate::catalogue`]).
//!
//! The system's own client: its certificates and its proxy settings, and nothing of a browser's.
//! Cookies, authentication and redirects are switched off for the request, so nothing is sent but
//! what is written here, and a proxy that wants a password is a failure. The calls wait on this
//! thread; past the limit a second thread closes the request under them, which ends them.

use std::ffi::c_void;
use std::io::Read as _;
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_AUTHENTICATION,
    WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_CONTENT_ENCODING,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE, WINHTTP_QUERY_TRANSFER_ENCODING,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::updates::{Answer, Failure, Request, Transport, USER_AGENT};

/// [`Transport`] through WinHTTP.
pub struct WinHttp;

impl Transport for WinHttp {
    fn get(&self, request: &Request<'_>) -> Result<Answer, Failure> {
        // Over TLS alone, through the system's proxy where it has one.
        let place = Place {
            host: request.server.host(),
            port: 443,
            flags: WINHTTP_FLAG_SECURE,
            proxy: WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        };
        get(&place, request)
    }
}

/// Where the request goes, and how.
struct Place {
    host: &'static str,
    port: u16,
    flags: WINHTTP_OPEN_REQUEST_FLAGS,
    proxy: WINHTTP_ACCESS_TYPE,
}

/// A WinHTTP handle, closed once: by whoever takes it out first.
#[derive(Clone)]
struct Handle(Arc<Mutex<Option<usize>>>);

impl Handle {
    /// Take in what a call returned: null is its failure.
    fn new(raw: *mut c_void) -> Result<(Self, *mut c_void), Failure> {
        if raw.is_null() {
            return Err(failed(&windows::core::Error::from_thread()));
        }
        Ok((Self(Arc::new(Mutex::new(Some(raw as usize)))), raw))
    }

    fn close(&self) {
        let raw = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(raw) = raw {
            // SAFETY: a handle WinHTTP gave and nobody closed: it was taken out just now.
            let _ = unsafe { WinHttpCloseHandle(raw as *mut c_void) };
        }
    }
}

/// Closes its handle at the end of the scope, if nobody did before.
struct Closing(Handle);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn failed(error: &windows::core::Error) -> Failure {
    Failure::other(format!("WinHTTP: {:#010x}", error.code().0))
}

/// Make `asked` at `server`; the body is read for a 200 alone.
fn get(server: &Place, asked: &Request<'_>) -> Result<Answer, Failure> {
    let within = asked.within;
    // SAFETY, all of it: every handle is one WinHTTP returned and is closed once (`Handle`). The
    // limit's thread may close the request between two calls: WinHTTP then refuses the next one,
    // as it ends one under way. Strings and buffers outlive the calls they are passed to, with
    // their own lengths.
    unsafe {
        let (session, raw_session) = Handle::new(WinHttpOpen(
            &HSTRING::from(USER_AGENT),
            server.proxy,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        let _session = Closing(session);
        let limit = i32::try_from(within.as_millis()).unwrap_or(i32::MAX).max(1);
        WinHttpSetTimeouts(raw_session, limit, limit, limit, limit).map_err(|e| failed(&e))?;
        let (connection, raw_connection) = Handle::new(WinHttpConnect(
            raw_session,
            &HSTRING::from(server.host),
            server.port,
            0,
        ))?;
        let _connection = Closing(connection);
        let (request, raw) = Handle::new(WinHttpOpenRequest(
            raw_connection,
            w!("GET"),
            &HSTRING::from(format!("/{}", asked.path)),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            server.flags,
        ))?;
        let _request = Closing(request.clone());
        let off =
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_REDIRECTS;
        WinHttpSetOption(
            Some(raw.cast_const()),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&off.to_ne_bytes()),
        )
        .map_err(|e| failed(&e))?;

        // Ends when `_done` goes with this scope, or closes the request at the limit.
        let (_done, waits) = crossbeam_channel::bounded::<()>(0);
        std::thread::Builder::new()
            .name("crossfx-http-limit".to_owned())
            .spawn(move || {
                if waits.recv_timeout(within) == Err(crossbeam_channel::RecvTimeoutError::Timeout) {
                    request.close();
                }
            })
            .map_err(|e| Failure::other(format!("no thread for the limit: {e}")))?;

        let mut headers = format!("{}\r\n", asked.accept);
        if let Some(etag) = asked.etag {
            headers.push_str(&format!("If-None-Match: {etag}\r\n"));
        }
        if asked.gzip {
            headers.push_str("Accept-Encoding: gzip\r\n");
        }
        let headers: Vec<u16> = headers.encode_utf16().collect();
        WinHttpSendRequest(raw, Some(&headers), None, 0, 0, 0).map_err(|e| failed(&e))?;
        WinHttpReceiveResponse(raw, std::ptr::null_mut()).map_err(|e| failed(&e))?;

        let mut status = 0_u32;
        let mut length = 4_u32;
        WinHttpQueryHeaders(
            raw,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &raw mut length,
            std::ptr::null_mut(),
        )
        .map_err(|e| failed(&e))?;
        let mut answer = Answer {
            status: u16::try_from(status).unwrap_or(0),
            etag: header(raw, WINHTTP_QUERY_ETAG),
            location: header(raw, WINHTTP_QUERY_LOCATION),
            body: Vec::new(),
        };
        if answer.status != 200 {
            return Ok(answer);
        }
        // WinHTTP may take a connection that closes early for the end of the body, so that something
        // else has to tell: the length, the last chunk, which WinHTTP itself waits for, or the end of
        // what gzip packed. WinHTTP could unpack it itself, but it does not say what it makes of a
        // packed body that breaks off.
        let promised = header(raw, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|length| length.trim().parse::<usize>().ok());
        let packed = asked.gzip
            && header(raw, WINHTTP_QUERY_CONTENT_ENCODING)
                .is_some_and(|encoding| encoding.trim().eq_ignore_ascii_case("gzip"));
        let chunked = header(raw, WINHTTP_QUERY_TRANSFER_ENCODING)
            .is_some_and(|coding| coding.trim().eq_ignore_ascii_case("chunked"));
        if asked.gzip && !packed && !chunked && promised.is_none() {
            return Err(Failure::other("the answer does not say where it ends"));
        }
        // What gzip cannot make smaller, it makes a little larger. The limit itself is on what comes
        // out (`unpack`).
        let most = if packed {
            asked.limit + asked.limit / 256 + 64
        } else {
            asked.limit
        };
        let mut chunk = vec![0_u8; 16 * 1024];
        loop {
            let mut read = 0_u32;
            WinHttpReadData(
                raw,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &raw mut read,
            )
            .map_err(|e| failed(&e))?;
            if read == 0 {
                if promised.is_some_and(|promised| answer.body.len() < promised) {
                    return Err(Failure::other("the answer broke off"));
                }
                if packed {
                    answer.body = unpack(&answer.body, asked.limit)?;
                }
                return Ok(answer);
            }
            answer.body.extend_from_slice(&chunk[..read as usize]);
            if answer.body.len() > most {
                return Err(Failure::other("the answer is too large"));
            }
        }
    }
}

/// What gzip packed into `packed`, no more than `limit` bytes of it. gzip ends with the length and
/// a checksum of what it packed: without them, or with others, this is a failure. It may pack the
/// body in several parts, each with an end of its own.
fn unpack(packed: &[u8], limit: usize) -> Result<Vec<u8>, Failure> {
    let mut body = Vec::new();
    flate2::read::MultiGzDecoder::new(packed)
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| Failure::other(format!("the answer broke off or is damaged: {e}")))?;
    if body.len() > limit {
        return Err(Failure::other("the answer is too large"));
    }
    Ok(body)
}

/// The header `query` of the answer on `request`; `None` where it has none, or a longer one than
/// CrossFX reads.
///
/// # Safety
/// `request` is a WinHTTP request, closed or not, whose answer was received.
unsafe fn header(request: *mut c_void, query: u32) -> Option<String> {
    let mut text = [0_u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: the buffer and its length in bytes, which comes back as the text's, without its NUL.
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            Some(text.as_mut_ptr().cast()),
            &raw mut bytes,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    String::from_utf16(text.get(..bytes as usize / 2)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    use crate::updates::{ACCEPT, SIZE_LIMIT, Server};
    use windows::Win32::Networking::WinHttp::WINHTTP_ACCESS_TYPE_NO_PROXY;

    /// Ask a server on this computer, without TLS, that answers one request with `answer` (or,
    /// with none, never): the request it read, and what came of it.
    fn ask(
        answer: Option<Vec<u8>>,
        etag: Option<&str>,
        within: Duration,
    ) -> (String, Result<Answer, Failure>) {
        // The update check's own values.
        let request = Request {
            server: Server::GitHub,
            path: "latest",
            accept: ACCEPT,
            etag,
            within,
            limit: SIZE_LIMIT,
            gzip: false,
        };
        ask_for(answer, &request)
    }

    /// [`ask`], with every part of the request the caller's.
    fn ask_for(
        answer: Option<Vec<u8>>,
        request: &Request<'_>,
    ) -> (String, Result<Answer, Failure>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = Place {
            host: "127.0.0.1",
            port: address.port(),
            flags: WINHTTP_OPEN_REQUEST_FLAGS(0),
            proxy: WINHTTP_ACCESS_TYPE_NO_PROXY,
        };
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            while !request.windows(4).any(|four| four == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            match answer {
                // The client may hang up on what it does not want to read.
                Some(answer) => drop(stream.write_all(&answer)),
                None => drop(stream.read(&mut chunk)),
            }
            String::from_utf8(request).unwrap()
        });
        let got = get(&server, request);
        // On a busy computer the limit may pass before the client has connected: the server is not
        // left waiting for it.
        drop(std::net::TcpStream::connect(address));
        (served.join().unwrap(), got)
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn the_request_says_what_the_update_check_says_and_nothing_more() {
        let body = "HTTP/1.1 200 OK\r\nETag: W/\"b\"\r\nSet-Cookie: a=b\r\nContent-Length: 2\r\n\
                    Connection: close\r\n\r\n{}";
        let (request, got) = ask(Some(body.into()), Some("W/\"a\""), LONG);
        assert_eq!(
            got,
            Ok(Answer {
                status: 200,
                etag: Some("W/\"b\"".to_owned()),
                location: None,
                body: b"{}".to_vec(),
            })
        );
        let mut lines: Vec<&str> = request.trim_end().split("\r\n").collect();
        assert_eq!(lines.remove(0), "GET /latest HTTP/1.1");
        lines.retain(|line| !line.starts_with("Host: 127.0.0.1"));
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "Accept: application/vnd.github+json",
                "Connection: Keep-Alive",
                "If-None-Match: W/\"a\"",
                "User-Agent: CrossFX",
            ]
        );
    }

    #[test]
    fn a_redirect_and_a_request_for_a_password_come_back_unanswered() {
        let moved = "HTTP/1.1 301 Moved\r\nLocation: http://127.0.0.1:1/x\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n";
        let (_, got) = ask(Some(moved.into()), None, LONG);
        let got = got.unwrap();
        assert_eq!(got.status, 301);
        assert_eq!(got.location.as_deref(), Some("http://127.0.0.1:1/x"));
        let password = "HTTP/1.1 401 No\r\nWWW-Authenticate: NTLM\r\nContent-Length: 0\r\n\
                        Connection: close\r\n\r\n";
        let (_, got) = ask(Some(password.into()), None, LONG);
        assert_eq!(got.unwrap().status, 401);
    }

    #[test]
    fn an_answer_past_the_size_limit_is_given_up() {
        let mut answer = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        answer.resize(answer.len() + SIZE_LIMIT + 1, b' ');
        let (_, got) = ask(Some(answer), None, LONG);
        assert_eq!(got, Err(Failure::other("the answer is too large")));
    }

    #[test]
    fn a_server_that_never_answers_is_given_up_at_the_limit() {
        let started = Instant::now();
        let (_, got) = ask(None, None, Duration::from_millis(300));
        assert!(got.is_err());
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// `body` in gzip's wrapping, stored as it is: what a packed answer is, without a packer.
    fn gzip(body: &[u8]) -> Vec<u8> {
        let mut crc = u32::MAX;
        for byte in body {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        let mut packed = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF];
        let mut blocks = body.chunks(0xFFFF).peekable();
        while let Some(block) = blocks.next() {
            packed.push(u8::from(blocks.peek().is_none()));
            let length = block.len() as u16;
            packed.extend_from_slice(&length.to_le_bytes());
            packed.extend_from_slice(&(!length).to_le_bytes());
            packed.extend_from_slice(block);
        }
        packed.extend_from_slice(&(!crc).to_le_bytes());
        packed.extend_from_slice(&(body.len() as u32).to_le_bytes());
        packed
    }

    fn list(limit: usize) -> Request<'static> {
        Request {
            server: Server::Opra,
            path: "database_v1.jsonl",
            accept: "Accept: */*",
            etag: None,
            within: LONG,
            limit,
            gzip: true,
        }
    }

    fn packed_answer(body: &[u8]) -> Vec<u8> {
        let packed = gzip(body);
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nETag: \"p\"\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            packed.len()
        )
        .into_bytes();
        answer.extend_from_slice(&packed);
        answer
    }

    #[test]
    fn a_packed_answer_is_asked_for_and_comes_back_unpacked() {
        let body: Vec<u8> = (0..200_000_u32).map(|n| (n * 7 % 251) as u8).collect();
        let (request, got) = ask_for(Some(packed_answer(&body)), &list(body.len()));
        let got = got.unwrap();
        assert!(got.body == body, "the body is not what was packed");
        assert_eq!(got.etag.as_deref(), Some("\"p\""));
        let mut lines: Vec<&str> = request.trim_end().split("\r\n").collect();
        assert_eq!(lines.remove(0), "GET /database_v1.jsonl HTTP/1.1");
        lines.retain(|line| !line.starts_with("Host: 127.0.0.1"));
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "Accept-Encoding: gzip",
                "Accept: */*",
                "Connection: Keep-Alive",
                "User-Agent: CrossFX",
            ]
        );
        // One byte over the limit, after it is unpacked.
        let (_, got) = ask_for(Some(packed_answer(&body)), &list(body.len() - 1));
        assert_eq!(got, Err(Failure::other("the answer is too large")));
        // A server that packs nothing is as good.
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let (_, got) = ask_for(Some(plain.to_vec()), &list(10));
        assert_eq!(got.unwrap().body, b"ok");
    }

    #[test]
    fn an_answer_that_breaks_off_is_a_failure() {
        let whole = packed_answer(&[b'x'; 100_000]);
        let (_, got) = ask_for(Some(whole[..whole.len() / 2].to_vec()), &list(1_000_000));
        assert!(got.is_err(), "{:?}", got.map(|answer| answer.body.len()));
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 900\r\nConnection: close\r\n\r\nok";
        let (_, got) = ask_for(Some(plain.to_vec()), &list(1000));
        assert!(got.is_err(), "{got:?}");
    }

    /// The server of the headphone list announces no length of a packed answer: gzip's own end
    /// tells whether it came whole, wherever it was cut and however the connection ended.
    #[test]
    fn a_packed_answer_without_a_length_is_known_by_its_end() {
        let body = [b'x'; 100_000];
        let packed = gzip(&body);
        let head = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nConnection: close\r\n\r\n";
        let to_the_close = |packed: &[u8]| [head, packed].concat();
        let (_, got) = ask_for(Some(to_the_close(&packed)), &list(body.len()));
        assert!(got.unwrap().body == body, "the body is not what was packed");
        // Cut inside, after the last block, and one byte before the end.
        for end in [packed.len() / 2, packed.len() - 8, packed.len() - 1] {
            let (_, got) = ask_for(Some(to_the_close(&packed[..end])), &list(body.len()));
            assert!(got.is_err(), "cut at {end} of {}", packed.len());
        }
        // In chunks, as the server sends it: whole, and with every chunk whole but the closing one
        // missing.
        let gzip_says = "Content-Encoding: gzip\r\n";
        let (_, got) = ask_for(Some(chunked(gzip_says, &packed, true)), &list(body.len()));
        assert!(got.unwrap().body == body, "the body is not what was packed");
        let half = &packed[..packed.len() / 2];
        let (_, got) = ask_for(Some(chunked(gzip_says, half, false)), &list(body.len()));
        assert!(got.is_err(), "{:?}", got.map(|answer| answer.body.len()));
        // Packed in two parts.
        let two = [gzip(&body[..30_000]), gzip(&body[30_000..])].concat();
        let (_, got) = ask_for(Some(to_the_close(&two)), &list(body.len()));
        assert!(got.unwrap().body == body, "the body is not what was packed");
        let (_, got) = ask_for(Some(to_the_close(&two)), &list(body.len() - 1));
        assert_eq!(got, Err(Failure::other("the answer is too large")));
        // Not packed and of no length: nothing would tell.
        let plain = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nok";
        let (_, got) = ask_for(Some(plain.to_vec()), &list(10));
        assert!(got.is_err(), "{got:?}");
    }

    /// `body` in chunks, each of them whole, with the closing one where `closed`.
    fn chunked(headers: &str, body: &[u8], closed: bool) -> Vec<u8> {
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\n{headers}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        for part in body.chunks(1000) {
            answer.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            answer.extend_from_slice(part);
            answer.extend_from_slice(b"\r\n");
        }
        if closed {
            answer.extend_from_slice(b"0\r\n\r\n");
        }
        answer
    }

    /// A server that stops packing the list sends it in chunks and announces no length: the last
    /// chunk tells whether it came whole.
    #[test]
    fn an_answer_in_chunks_that_is_not_packed_is_known_by_its_last_chunk() {
        let body = [b'x'; 5000];
        let (_, got) = ask_for(Some(chunked("", &body, true)), &list(body.len()));
        assert_eq!(got.unwrap().body, body);
        let (_, got) = ask_for(Some(chunked("", &body, false)), &list(body.len()));
        assert!(got.is_err(), "{:?}", got.map(|answer| answer.body.len()));
    }
}
