//! The HTTP/1.1 subset the loopback server speaks (design §2.2): `GET` only, a head of at most
//! 8 KiB read within 2 s of the accept, a target of at most 512 ASCII bytes whose path segments and
//! query values are `[A-Za-z0-9._-]`, no body, exactly one `Host`, and `Connection: close` on every
//! answer. Every answer carries the same protective headers and never `Access-Control-*` or a
//! cookie.
//!
//! The parser works on the bytes of one head; [`read_head`] gathers them from a socket under the
//! deadline. Nothing here knows the routes: [`super::api`] does.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// The largest head read, request line and headers (a large `Cookie` included) together.
pub const MAX_HEAD: usize = 8 * 1024;
/// The longest request target.
pub const MAX_TARGET: usize = 512;
/// The longest query name and query value.
pub const MAX_VALUE: usize = 32;
/// The most query pairs one target may carry.
pub const MAX_QUERY_PAIRS: usize = 32;
/// The time from the accept within which the whole head must have arrived.
pub const READ_DEADLINE: Duration = Duration::from_secs(2);
/// The time the whole answer may take to write.
pub const WRITE_DEADLINE: Duration = Duration::from_secs(2);

/// Why a request was refused before any route saw it, with its status code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `400`: malformed, a body, a missing or repeated `Host`, a character outside the set.
    BadRequest,
    /// `405`: any method but `GET` (`OPTIONS` included: no preflight is ever answered).
    MethodNotAllowed,
    /// `414`: a target longer than [`MAX_TARGET`].
    TargetTooLong,
    /// `431`: a head longer than [`MAX_HEAD`].
    HeadTooLarge,
}

impl Refusal {
    /// The status code the refusal is answered with.
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::MethodNotAllowed => 405,
            Self::TargetTooLong => 414,
            Self::HeadTooLarge => 431,
        }
    }
}

/// Why no head could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// More than [`MAX_HEAD`] bytes without the blank line that ends a head: answered `431`.
    TooLarge,
    /// The deadline passed first (a slow or silent client): closed without an answer.
    TimedOut,
    /// The client closed the connection, or the socket failed: nothing to answer.
    Closed,
}

/// One parsed request: the target and the few headers the server reads. Every other header,
/// `Cookie` included, is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The path, `/` and `[A-Za-z0-9._-]` only.
    pub path: String,
    /// The query pairs in order; a name without `=` has an empty value.
    pub query: Vec<(String, String)>,
    /// The `Host` header, exactly as sent.
    pub host: String,
    /// `X-CrossFX-Key`.
    pub key: Option<String>,
    /// `Sec-Fetch-Site`, lower case.
    pub fetch_site: Option<String>,
    /// `Sec-Fetch-Dest`, lower case.
    pub fetch_dest: Option<String>,
    /// `Origin`, as sent.
    pub origin: Option<String>,
}

impl Request {
    /// The first value of the query parameter `name`.
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Whether `byte` is one of the characters a path segment, query name or query value may hold.
const fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

/// Whether `text` is a token of `min..=max` such characters.
fn is_token(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len()) && text.bytes().all(is_token_byte)
}

/// Read one head from `stream`: everything up to and including the blank line, within the
/// deadline, never more than [`MAX_HEAD`] bytes. Bytes after the blank line are not read.
///
/// # Errors
/// [`ReadError`]: too large, too slow, or closed.
pub fn read_head(stream: &mut TcpStream, deadline: Instant) -> Result<Vec<u8>, ReadError> {
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ReadError::TimedOut);
        }
        stream
            .set_read_timeout(Some(left))
            .map_err(|_| ReadError::Closed)?;
        // Never read past the largest head plus the four bytes that may complete its end.
        let room = (MAX_HEAD + 4 - head.len()).min(chunk.len());
        let read = match stream.read(&mut chunk[..room]) {
            Ok(0) => return Err(ReadError::Closed),
            Ok(read) => read,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(ReadError::TimedOut);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ReadError::Closed),
        };
        let from = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head_end(&head, from) {
            if end > MAX_HEAD {
                return Err(ReadError::TooLarge);
            }
            head.truncate(end);
            return Ok(head);
        }
        if head.len() >= MAX_HEAD + 4 {
            return Err(ReadError::TooLarge);
        }
    }
}

/// Where the head in `bytes` ends (just past its blank line), searching from `from`; a bare LF
/// ends a line too.
fn head_end(bytes: &[u8], from: usize) -> Option<usize> {
    (from..bytes.len()).find_map(|at| {
        if bytes[at..].starts_with(b"\r\n\r\n") {
            Some(at + 4)
        } else if bytes[at..].starts_with(b"\n\n") {
            Some(at + 2)
        } else if bytes[at..].starts_with(b"\n\r\n") {
            Some(at + 3)
        } else {
            None
        }
    })
}

/// Whether the head names an `X-CrossFX-Key` header: the lines and the name [`parse`] reads, found
/// without a copy, so that a refused request still costs none. Only whether the header is there
/// is told, never whether its value is the key (that is the API's check, in constant time).
#[must_use]
pub fn carries_key(head: &[u8]) -> bool {
    head.split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .skip(1)
        .take_while(|line| !line.is_empty())
        .any(|line| {
            line.iter()
                .position(|&byte| byte == b':')
                .is_some_and(|colon| line[..colon].eq_ignore_ascii_case(b"x-crossfx-key"))
        })
}

/// Parse one head.
///
/// # Errors
/// [`Refusal`]: the status the request is answered with.
pub fn parse(head: &[u8]) -> Result<Request, Refusal> {
    if head.len() > MAX_HEAD {
        return Err(Refusal::HeadTooLarge);
    }
    let mut lines = head
        .split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let request_line = lines.next().ok_or(Refusal::BadRequest)?;
    let request_line = std::str::from_utf8(request_line).map_err(|_| Refusal::BadRequest)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::BadRequest);
    };
    if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(Refusal::BadRequest);
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(Refusal::BadRequest);
    }
    if method != "GET" {
        return Err(Refusal::MethodNotAllowed);
    }

    let mut host = Vec::new();
    let mut key = Vec::new();
    let mut fetch_site = Vec::new();
    let mut fetch_dest = Vec::new();
    let mut origin = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line[0] == b' ' || line[0] == b'\t' {
            // Folded header lines are obsolete and a classic smuggling vector.
            return Err(Refusal::BadRequest);
        }
        let colon = line
            .iter()
            .position(|&byte| byte == b':')
            .ok_or(Refusal::BadRequest)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if name.is_empty() || !name.iter().all(|&byte| is_header_name_byte(byte)) {
            return Err(Refusal::BadRequest);
        }
        let name = std::str::from_utf8(name)
            .map_err(|_| Refusal::BadRequest)?
            .to_ascii_lowercase();
        let slot = match name.as_str() {
            "host" => &mut host,
            "x-crossfx-key" => &mut key,
            "sec-fetch-site" => &mut fetch_site,
            "sec-fetch-dest" => &mut fetch_dest,
            "origin" => &mut origin,
            "transfer-encoding" => return Err(Refusal::BadRequest),
            "content-length" => {
                let value = header_value(value)?;
                if value != "0" {
                    return Err(Refusal::BadRequest);
                }
                continue;
            }
            // Everything else, a `Cookie` from a manager that ignores `anonymous` included.
            _ => continue,
        };
        slot.push(header_value(value)?);
    }

    let single = |values: Vec<String>| -> Result<Option<String>, Refusal> {
        match values.len() {
            0 => Ok(None),
            1 => Ok(values.into_iter().next()),
            _ => Err(Refusal::BadRequest),
        }
    };
    let host = single(host)?.ok_or(Refusal::BadRequest)?;
    let key = single(key)?;
    let fetch_site = single(fetch_site)?.map(|value| value.to_ascii_lowercase());
    let fetch_dest = single(fetch_dest)?.map(|value| value.to_ascii_lowercase());
    let origin = single(origin)?;
    let (path, query) = parse_target(target)?;
    Ok(Request {
        path,
        query,
        host,
        key,
        fetch_site,
        fetch_dest,
        origin,
    })
}

/// Whether `byte` may be part of a header name (an RFC 9110 token).
const fn is_header_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// The value of a header the server reads: visible ASCII and spaces, trimmed.
fn header_value(value: &[u8]) -> Result<String, Refusal> {
    if !value
        .iter()
        .all(|&byte| byte == b' ' || byte == b'\t' || byte.is_ascii_graphic())
    {
        return Err(Refusal::BadRequest);
    }
    let value = std::str::from_utf8(value).map_err(|_| Refusal::BadRequest)?;
    Ok(value.trim_matches([' ', '\t']).to_owned())
}

/// Split a target into its path and query pairs, checking every character.
fn parse_target(target: &str) -> Result<(String, Vec<(String, String)>), Refusal> {
    if target.len() > MAX_TARGET {
        return Err(Refusal::TargetTooLong);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if !path.starts_with('/') || !path.bytes().all(|byte| byte == b'/' || is_token_byte(byte)) {
        return Err(Refusal::BadRequest);
    }
    let mut pairs = Vec::new();
    for piece in query.split('&').filter(|piece| !piece.is_empty()) {
        let (name, value) = piece.split_once('=').unwrap_or((piece, ""));
        if !is_token(name, 1, MAX_VALUE) || !is_token(value, 0, MAX_VALUE) {
            return Err(Refusal::BadRequest);
        }
        pairs.push((name.to_owned(), value.to_owned()));
        if pairs.len() > MAX_QUERY_PAIRS {
            return Err(Refusal::BadRequest);
        }
    }
    Ok((path.to_owned(), pairs))
}

/// One answer. Every answer gets the protective headers, `Content-Length` and
/// `Connection: close` when it is written ([`Response::to_bytes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// `Content-Type`, when there is a body.
    pub content_type: Option<&'static str>,
    /// Further headers: `X-CrossFX-Proof`, `Content-Security-Policy`, `Retry-After`.
    pub headers: Vec<(&'static str, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Response {
    /// An answer with no body.
    #[must_use]
    pub const fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// An answer with a body of the given type.
    #[must_use]
    pub fn with_body(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: Some(content_type),
            headers: Vec::new(),
            body: body.into(),
        }
    }

    /// The same answer with one more header.
    #[must_use]
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// The value of the header `name` (case-insensitive), for the tests and the server's own
    /// checks.
    #[must_use]
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The answer as written on the wire.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        use std::fmt::Write as _;
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        if let Some(content_type) = self.content_type {
            let _ = write!(head, "Content-Type: {content_type}\r\n");
        }
        let _ = write!(head, "Content-Length: {}\r\n", self.body.len());
        head.push_str(
            "Cache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\n\
             Referrer-Policy: no-referrer\r\n\
             Connection: close\r\n",
        );
        for (name, value) in &self.headers {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

/// The reason phrase of each status the server sends.
const fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        410 => "Gone",
        414 => "URI Too Long",
        421 => "Misdirected Request",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// The most one write call hands the socket, so that a slow reader meets the deadline between
/// calls.
const WRITE_CHUNK: usize = 16 * 1024;

/// Write `response` to `stream` within [`WRITE_DEADLINE`] in all and close the sending side.
pub fn write_response(stream: &mut TcpStream, response: &Response) {
    write_response_by(stream, response, Instant::now() + WRITE_DEADLINE);
}

/// [`write_response`] by `deadline`: the whole answer, not each call (a reader taking a few bytes
/// now and then would otherwise hold a worker for ever, review finding pa8). Whatever is not
/// written by then is dropped with the connection. Returns whether all of it was written.
pub fn write_response_by(stream: &mut TcpStream, response: &Response, deadline: Instant) -> bool {
    let bytes = response.to_bytes();
    let mut sent = 0;
    while sent < bytes.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_write_timeout(Some(left)).is_err() {
            break;
        }
        let end = (sent + WRITE_CHUNK).min(bytes.len());
        match stream.write(&bytes[sent..end]) {
            Ok(0) => break,
            Ok(written) => sent += written,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let complete = sent == bytes.len();
    if complete {
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    } else {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    complete
}

/// The global rate limit: `rate` tokens a second, at most `burst` saved (design §2.2: 200 a
/// second, a burst of 100; an empty bucket is answered `503 Retry-After: 1`).
#[derive(Debug, Clone)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last_ms: u64,
}

impl TokenBucket {
    /// A full bucket.
    #[must_use]
    pub fn new(rate: f64, burst: f64) -> Self {
        Self {
            rate,
            burst,
            tokens: burst,
            last_ms: 0,
        }
    }

    /// Take one token at `now_ms`, if there is one.
    pub fn take(&mut self, now_ms: u64) -> bool {
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = self.last_ms.max(now_ms);
        #[allow(clippy::cast_precision_loss)] // milliseconds since the server started
        let refill = elapsed as f64 * self.rate / 1000.0;
        self.tokens = (self.tokens + refill).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(target: &str, extra: &str) -> Vec<u8> {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n{extra}\r\n").into_bytes()
    }

    #[test]
    fn a_plain_get_is_read_with_its_query_and_headers() {
        let request = parse(&get(
            "/v1/state?c=0123456789abcdef&v=12&k=&x",
            "X-CrossFX-Key: abc\r\nSec-Fetch-Site: None\r\nSec-Fetch-Dest: EMPTY\r\n\
             Origin: chrome-extension://abc\r\nAccept: */*\r\n",
        ))
        .unwrap();
        assert_eq!(request.path, "/v1/state");
        assert_eq!(request.param("c"), Some("0123456789abcdef"));
        assert_eq!(request.param("v"), Some("12"));
        assert_eq!(request.param("k"), Some(""));
        assert_eq!(request.param("x"), Some(""));
        assert_eq!(request.param("z"), None);
        assert_eq!(request.host, "127.0.0.1:1");
        assert_eq!(request.key.as_deref(), Some("abc"));
        assert_eq!(request.fetch_site.as_deref(), Some("none"));
        assert_eq!(request.fetch_dest.as_deref(), Some("empty"));
        assert_eq!(request.origin.as_deref(), Some("chrome-extension://abc"));
    }

    #[test]
    fn every_method_but_get_is_refused_with_405() {
        for method in [
            "OPTIONS", "POST", "PUT", "HEAD", "DELETE", "PATCH", "CONNECT", "TRACE",
        ] {
            let head = format!("{method} /v1/state HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n");
            assert_eq!(
                parse(head.as_bytes()),
                Err(Refusal::MethodNotAllowed),
                "{method}"
            );
        }
        assert_eq!(Refusal::MethodNotAllowed.status(), 405);
    }

    #[test]
    fn a_missing_or_repeated_host_is_refused() {
        assert_eq!(
            parse(b"GET / HTTP/1.1\r\nAccept: */*\r\n\r\n"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse(&get("/", "Host: 127.0.0.1:1\r\n")),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse(&get("/", "X-CrossFX-Key: a\r\nX-CrossFX-Key: b\r\n")),
            Err(Refusal::BadRequest)
        );
    }

    #[test]
    fn a_body_is_refused_and_an_empty_one_passes() {
        assert_eq!(
            parse(&get("/", "Content-Length: 5\r\n")),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse(&get("/", "Transfer-Encoding: chunked\r\n")),
            Err(Refusal::BadRequest)
        );
        assert!(parse(&get("/", "Content-Length: 0\r\n")).is_ok());
    }

    #[test]
    fn the_target_holds_only_the_allowed_characters_and_lengths() {
        for bad in [
            "/v1/state%20",
            "/v1/st ate",
            "/v1/state?c=a+b",
            "/v1/state?c=%41",
            "/install/../x",
            "v1/state",
            "*",
            "http://127.0.0.1:1/v1/state",
            "/v1/state#x",
            "/v1/state?c=\u{e9}",
            "/v1/state?=1",
        ] {
            let head = format!("GET {bad} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n");
            let parsed = parse(head.as_bytes());
            // `..` is in the character set; it only reaches no route (exact matches only).
            if bad == "/install/../x" {
                assert!(parsed.is_ok());
                continue;
            }
            assert!(
                matches!(parsed, Err(Refusal::BadRequest | Refusal::MethodNotAllowed)),
                "{bad}: {parsed:?}"
            );
        }
        let long_value = format!("/v1/state?c={}", "a".repeat(MAX_VALUE + 1));
        assert_eq!(parse(&get(&long_value, "")), Err(Refusal::BadRequest));
        let at_limit = format!("/v1/state?c={}", "a".repeat(MAX_VALUE));
        assert!(parse(&get(&at_limit, "")).is_ok());
        let many: Vec<String> = (0..=MAX_QUERY_PAIRS).map(|i| format!("a{i}=1")).collect();
        let many = format!("/v1/state?{}", many.join("&"));
        assert_eq!(parse(&get(&many, "")), Err(Refusal::BadRequest));
        let long_target = format!("/{}", "a".repeat(MAX_TARGET));
        assert_eq!(parse(&get(&long_target, "")), Err(Refusal::TargetTooLong));
    }

    #[test]
    fn a_large_cookie_is_ignored_and_an_oversized_head_refused() {
        let cookie = format!("Cookie: session={}\r\n", "x".repeat(6000));
        let request = parse(&get("/v1/hello", &cookie)).unwrap();
        assert_eq!(request.path, "/v1/hello");
        let huge = format!("Cookie: session={}\r\n", "x".repeat(MAX_HEAD));
        assert_eq!(parse(&get("/", &huge)), Err(Refusal::HeadTooLarge));
    }

    #[test]
    fn malformed_heads_are_refused() {
        for head in [
            &b"GET /\r\nHost: 127.0.0.1:1\r\n\r\n"[..],
            b"GET / HTTP/2\r\nHost: 127.0.0.1:1\r\n\r\n",
            b"GET  / HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n",
            b"GET / HTTP/1.1\r\nHost 127.0.0.1:1\r\n\r\n",
            b"GET / HTTP/1.1\r\nHost: 127.0.0.1:1\r\n folded\r\n\r\n",
            b"GET / HTTP/1.1\r\nBad Name: x\r\nHost: 127.0.0.1:1\r\n\r\n",
            b"GET / HTTP/1.1\r\nHost: 127.0.0.1:1\x01\r\n\r\n",
            b"",
        ] {
            assert_eq!(parse(head), Err(Refusal::BadRequest), "{head:?}");
        }
    }

    #[test]
    fn every_answer_carries_the_protective_headers_and_never_cors_or_cookies() {
        let bytes = Response::with_body(200, "application/json", "{}")
            .header("X-CrossFX-Proof", "p")
            .to_bytes();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        for header in [
            "Content-Type: application/json\r\n",
            "Content-Length: 2\r\n",
            "Cache-Control: no-store\r\n",
            "X-Content-Type-Options: nosniff\r\n",
            "Cross-Origin-Resource-Policy: same-origin\r\n",
            "Referrer-Policy: no-referrer\r\n",
            "Connection: close\r\n",
            "X-CrossFX-Proof: p\r\n",
        ] {
            assert!(text.contains(header), "{header}");
        }
        assert!(text.ends_with("\r\n\r\n{}"));
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("access-control"));
        assert!(!lower.contains("set-cookie"));
        let empty = String::from_utf8(Response::empty(404).to_bytes()).unwrap();
        assert!(empty.contains("Content-Length: 0\r\n") && empty.ends_with("\r\n\r\n"));
    }

    #[test]
    fn the_key_header_is_found_where_the_parser_would_read_it() {
        let with = |head: &str| carries_key(head.as_bytes());
        assert!(with(
            "GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Key: k\r\n\r\n"
        ));
        assert!(with("GET / HTTP/1.1\r\nhost: h\r\nx-crossfx-key:k\r\n\r\n"));
        assert!(with("GET / HTTP/1.1\nHOST: h\nX-CROSSFX-KEY: \n\n"));
        // Whatever the value, even none: the key is the API's to judge.
        assert!(with("GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Key:\r\n\r\n"));
        assert!(!with("GET / HTTP/1.1\r\nHost: h\r\n\r\n"));
        assert!(!with(""));
        // The name is the whole text before the colon: no longer, shorter or spaced name is it.
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Keys: k\r\n\r\n"
        ));
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Ke: k\r\n\r\n"
        ));
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Key : k\r\n\r\n"
        ));
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\nY-X-CrossFX-Key: k\r\n\r\n"
        ));
        // Not in the request line, not in another header's value, not after the blank line.
        assert!(!with("GET /x-crossfx-key: HTTP/1.1\r\nHost: h\r\n\r\n"));
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\nCookie: x-crossfx-key: k\r\n\r\n"
        ));
        assert!(!with(
            "GET / HTTP/1.1\r\nHost: h\r\n\r\nX-CrossFX-Key: k\r\n\r\n"
        ));
    }

    #[test]
    fn what_the_parser_reads_as_the_key_is_what_the_scan_finds() {
        for head in [
            "GET / HTTP/1.1\r\nHost: h\r\nX-CrossFX-Key: k\r\n\r\n",
            "GET / HTTP/1.1\r\nx-crossfx-key: k\r\nHost: h\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: h\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: h\r\nCookie: x-crossfx-key: k\r\n\r\n",
        ] {
            let parsed = parse(head.as_bytes()).unwrap();
            assert_eq!(carries_key(head.as_bytes()), parsed.key.is_some(), "{head}");
        }
    }

    #[test]
    fn the_bucket_allows_its_burst_then_its_rate() {
        let mut bucket = TokenBucket::new(200.0, 100.0);
        assert_eq!((0..100).filter(|_| bucket.take(0)).count(), 100);
        assert!(!bucket.take(0));
        // 200 a second: one token every 5 ms.
        assert!(bucket.take(5));
        assert!(!bucket.take(5));
        // Never more than the burst, however long the pause.
        assert_eq!((0..1000).filter(|_| bucket.take(60_000)).count(), 100);
    }
}
