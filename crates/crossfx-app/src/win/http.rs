//! One HTTPS GET through WinHTTP, for the update check ([`crate::updates`]).
//!
//! The system's own client: its certificates and its proxy settings, and nothing of a browser's.
//! Cookies, authentication and redirects are switched off for the request, so nothing is sent but
//! what is written here, and a proxy that wants a password is a failure. The calls wait on this
//! thread; past the limit a second thread closes the request under them, which ends them.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_AUTHENTICATION,
    WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_ETAG,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::updates::{ACCEPT, Answer, Failure, ORIGIN, SIZE_LIMIT, Transport, USER_AGENT};

/// [`Transport`] through WinHTTP.
pub struct WinHttp;

impl Transport for WinHttp {
    fn get(&self, url: &str, etag: Option<&str>, within: Duration) -> Result<Answer, Failure> {
        let path = url
            .strip_prefix(ORIGIN)
            .ok_or_else(|| Failure::other("not an address of api.github.com"))?;
        get(&GITHUB, &format!("/{path}"), etag, within)
    }
}

/// Who is asked, and how.
struct Server {
    host: &'static str,
    port: u16,
    flags: WINHTTP_OPEN_REQUEST_FLAGS,
    proxy: WINHTTP_ACCESS_TYPE,
}

/// GitHub's API: over TLS alone, through the system's proxy where it has one.
const GITHUB: Server = Server {
    host: "api.github.com",
    port: 443,
    flags: WINHTTP_FLAG_SECURE,
    proxy: WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
};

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

/// GET `path` from `server`; the body is read for a 200 alone.
fn get(
    server: &Server,
    path: &str,
    etag: Option<&str>,
    within: Duration,
) -> Result<Answer, Failure> {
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
            &HSTRING::from(path),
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

        let mut headers = format!("{ACCEPT}\r\n");
        if let Some(etag) = etag {
            headers.push_str(&format!("If-None-Match: {etag}\r\n"));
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
                return Ok(answer);
            }
            answer.body.extend_from_slice(&chunk[..read as usize]);
            if answer.body.len() > SIZE_LIMIT {
                return Err(Failure::other("the answer is too large"));
            }
        }
    }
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
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::time::Instant;
    use windows::Win32::Networking::WinHttp::WINHTTP_ACCESS_TYPE_NO_PROXY;

    /// Ask a server on this computer, without TLS, that answers one request with `answer` (or,
    /// with none, never): the request it read, and what came of it.
    fn ask(
        answer: Option<Vec<u8>>,
        etag: Option<&str>,
        within: Duration,
    ) -> (String, Result<Answer, Failure>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = Server {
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
        let got = get(&server, "/latest", etag, within);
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
}
