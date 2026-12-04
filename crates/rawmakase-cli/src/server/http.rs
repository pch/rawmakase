//! `rawmakase-cli serve`: one render job per HTTP/1.1 request, over the
//! standard library's TCP sockets.
//!
//! `POST /v1/jobs` takes a [`RenderRequest`] as JSON and answers, once the job
//! has ended, with its [`JobReport`]; `GET /v1/health` answers with the
//! server's [`super::ServerStatus`]. Each connection carries one request and
//! is closed after the answer (`Connection: close`); chunked request bodies
//! are refused.
//!
//! While a job runs, a watcher peeks at its connection: the client closing
//! or resetting it cancels the job, so a client that gives up frees its
//! worker and memory at once. A client must therefore keep its side open
//! (no half-close) until the answer arrives. The server is written on plain
//! sockets because `tiny_http`, the obvious crate, cannot see a disconnect
//! while a handler runs.
use super::{JobServer, bad_request};
use crate::captured_job::{JobReport, RenderRequest};
use anyhow::Result;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The largest request head (request line and headers).
const MAX_HEAD_BYTES: usize = 64 * 1024;
/// The largest request body: a recipe, an XMP and an inline profile.
const MAX_BODY_BYTES: usize = 48 * 1024 * 1024;
/// How long a client may take to send its whole request.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Connections served at once beyond the jobs the server admits: room for
/// health checks and refusals while the queue is full.
const SPARE_CONNECTIONS: usize = 16;
/// How long writing the answer may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the accept loop and disconnect watchers look again.
const POLL: Duration = Duration::from_millis(25);

/// Options of the HTTP front end.
#[derive(Clone, Default)]
pub struct HttpOptions {
    /// The bearer token clients must send, when one is configured. Without
    /// one, only requests naming a loopback `Host` are served, so a web page
    /// rebinding its own name to this computer is refused.
    pub token: Option<Arc<str>>,
}

/// Accepts connections on `listener` until `stop` is set, each on its own
/// thread. Returns once the listener is closed; admitted jobs keep running
/// and the caller drains them ([`JobServer::shutdown`]).
pub fn serve(
    listener: TcpListener,
    server: &JobServer,
    options: &HttpOptions,
    stop: &AtomicBool,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    let most = server.max_queue() + SPARE_CONNECTIONS;
    let open = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if open.load(Ordering::SeqCst) >= most {
                    // Refused without reading: a flood of idle connections
                    // must not grow threads and buffers without bound.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    let _ = respond(
                        &mut stream,
                        503,
                        &[],
                        br#"{"status":"rejected","error_code":"too_many_connections"}"#,
                    );
                    // Briefly, as this blocks accepting: enough for a request
                    // sent with the connection, so the client gets the 503.
                    linger_for(&stream, OVER_CAP_LINGER, MAX_HEAD_BYTES as u64);
                    continue;
                }
                open.fetch_add(1, Ordering::SeqCst);
                let guard = OpenConnection(Arc::clone(&open));
                let server = server.clone();
                let options = options.clone();
                let spawned = std::thread::Builder::new()
                    .name("rawmakase-http".into())
                    .spawn(move || {
                        let _guard = guard;
                        handle(stream, &server, &options);
                    });
                // The connection is dropped (and its count with it); the
                // server keeps serving the others.
                if let Err(e) = spawned {
                    eprintln!("rawmakase-cli serve: could not start a connection thread: {e}");
                    std::thread::sleep(POLL);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // A connection that failed before it was accepted (reset by its
            // peer, out of descriptors for a moment) must not end the server.
            Err(e) => {
                eprintln!("rawmakase-cli serve: accept failed: {e}");
                std::thread::sleep(POLL);
            }
        }
    }
    Ok(())
}

/// One open connection, counted until its thread ends.
struct OpenConnection(Arc<AtomicUsize>);

impl Drop for OpenConnection {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A parsed request.
struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Why a request could not be read.
enum ReadError {
    /// Answer with this status and message.
    Answer(u16, String),
    /// The client went away; nothing to answer.
    Gone,
}

/// How long, and for how many bytes, [`linger`] waits for a refused client
/// to stop sending.
const LINGER_TIME: Duration = Duration::from_secs(2);
const LINGER_BYTES: u64 = 1 << 20;
/// [`linger_for`]'s time for a connection refused over the cap, on the
/// accepting thread.
const OVER_CAP_LINGER: Duration = Duration::from_millis(20);

/// Closes a connection whose request was refused before it was read to its
/// end. Closing with unread bytes makes the operating system reset the
/// connection, and the client may then lose the answer already sent; so the
/// write side is shut first and what the client still sends is read and
/// dropped, for a bounded time and number of bytes.
fn linger(stream: &TcpStream) {
    linger_for(stream, LINGER_TIME, LINGER_BYTES);
}

/// [`linger`] for at most `time` and `bytes`.
fn linger_for(stream: &TcpStream, time: Duration, bytes: u64) {
    let _ = stream.shutdown(Shutdown::Write);
    let until = Instant::now() + time;
    let mut left = bytes;
    let mut buf = [0u8; 8192];
    let mut reader = stream;
    while left > 0 {
        let Some(wait) = until.checked_duration_since(Instant::now()) else {
            return;
        };
        if wait.is_zero() || stream.set_read_timeout(Some(wait)).is_err() {
            return;
        }
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => left = left.saturating_sub(n as u64),
        }
    }
}

fn handle(stream: TcpStream, server: &JobServer, options: &HttpOptions) {
    // Accepted sockets inherit non-blocking mode on some platforms.
    if stream.set_nonblocking(false).is_err()
        || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
    {
        return;
    }
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let deadline = Instant::now() + READ_TIMEOUT;
    let request = match read_request(&stream, &mut writer, deadline, |head| {
        admissible(head, options)
    }) {
        Ok(r) => r,
        Err(ReadError::Answer(401, _)) => {
            let _ = respond(
                &mut writer,
                401,
                &[("WWW-Authenticate", "Bearer")],
                br#"{"status":"rejected","error_code":"unauthorized"}"#,
            );
            linger(&stream);
            return;
        }
        Err(ReadError::Answer(status, message)) => {
            let _ = respond_json(&mut writer, status, &bad_request(&message));
            linger(&stream);
            return;
        }
        Err(ReadError::Gone) => return,
    };
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/health") => {
            let body = serde_json::to_vec(&server.status()).unwrap_or_default();
            let _ = respond(&mut writer, 200, &[], &body);
        }
        ("POST", "/v1/jobs") => {
            let render: RenderRequest = match serde_json::from_slice(&request.body) {
                Ok(r) => r,
                Err(e) => {
                    let report = bad_request(&format!("request body is not a render job: {e}"));
                    let _ = respond_json(&mut writer, 400, &report);
                    return;
                }
            };
            let admission = match server.admit(render.id.clone()) {
                Ok(a) => a,
                Err(report) => {
                    let _ = respond_json(&mut writer, report.http_status(), &report);
                    return;
                }
            };
            let report = {
                let _watch = DisconnectWatch::start(&stream, admission.cancel_flag());
                admission.run(&render)
            };
            let _ = respond_json(&mut writer, report.http_status(), &report);
            // Freed only now, so a drain waits for the answer to be written.
            drop(admission);
        }
        (_, "/v1/health" | "/v1/jobs") => {
            let _ = respond(
                &mut writer,
                405,
                &[],
                br#"{"status":"rejected","error_code":"method_not_allowed"}"#,
            );
        }
        _ => {
            let _ = respond(
                &mut writer,
                404,
                &[],
                br#"{"status":"rejected","error_code":"not_found"}"#,
            );
        }
    }
    let _ = writer.flush();
    let _ = writer.shutdown(Shutdown::Write);
}

/// Whether a request's head may be served, checked before its body is read:
/// the bearer token when one is configured, else a loopback `Host`; and a
/// job sent as `application/json`, which a web page can only send after a
/// CORS preflight this server never answers.
fn admissible(head: &Request, options: &HttpOptions) -> Result<(), ReadError> {
    match &options.token {
        Some(token) => {
            if !authorized(head.header("authorization"), token) {
                return Err(ReadError::Answer(401, "unauthorized".into()));
            }
        }
        None => {
            if !head.header("host").is_some_and(loopback_host) {
                return Err(ReadError::Answer(
                    403,
                    "Host must name this computer (localhost or a loopback address)".into(),
                ));
            }
        }
    }
    if head.method == "POST" {
        let json = head.header("content-type").is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        });
        if !json {
            return Err(ReadError::Answer(
                415,
                "send the job as Content-Type: application/json".into(),
            ));
        }
    }
    Ok(())
}

/// Whether a `Host` header names a loopback address or `localhost`.
fn loopback_host(host: &str) -> bool {
    let host = host.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map_or(host, |(name, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) {
                name
            } else {
                host
            }
        })
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Compares the `Authorization` header with `Bearer <token>` in time that
/// does not depend on where they first differ.
fn authorized(header: Option<&str>, token: &str) -> bool {
    let Some(given) = header.and_then(|h| h.strip_prefix("Bearer ")) else {
        return false;
    };
    let (a, b) = (given.as_bytes(), token.as_bytes());
    let mut diff = u8::from(a.len() != b.len());
    for (i, &x) in b.iter().enumerate() {
        diff |= x ^ a.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

/// Reads a request by `deadline`, calling `check` on its head before the
/// body is read.
fn read_request(
    stream: &TcpStream,
    writer: &mut TcpStream,
    deadline: Instant,
    check: impl FnOnce(&Request) -> Result<(), ReadError>,
) -> Result<Request, ReadError> {
    let timed = DeadlineReader { stream, deadline };
    let mut reader = BufReader::new(timed.take((MAX_HEAD_BYTES + MAX_BODY_BYTES) as u64));
    let mut head_bytes = 0usize;
    let mut line = String::new();
    let mut read_line = |reader: &mut BufReader<_>, line: &mut String| -> Result<(), ReadError> {
        line.clear();
        // One byte past what the head may still use, so a line with no end
        // stops there and is answered 431 instead of growing.
        let room = (MAX_HEAD_BYTES - head_bytes + 1) as u64;
        let n = reader
            .take(room)
            .read_line(line)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    ReadError::Answer(408, "request timed out".into())
                }
                std::io::ErrorKind::InvalidData => {
                    ReadError::Answer(400, "request head is not UTF-8".into())
                }
                _ => ReadError::Gone,
            })?;
        if n == 0 {
            return Err(ReadError::Gone);
        }
        head_bytes += n;
        if head_bytes > MAX_HEAD_BYTES {
            return Err(ReadError::Answer(431, "request head too large".into()));
        }
        Ok(())
    };
    read_line(&mut reader, &mut line)?;
    let mut parts = line.trim_end().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ReadError::Answer(400, "malformed request line".into()));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(ReadError::Answer(505, "only HTTP/1.x is served".into()));
    }
    let method = method.to_string();
    let path = target.split('?').next().unwrap_or(target).to_string();
    let mut headers = Vec::new();
    loop {
        read_line(&mut reader, &mut line)?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(ReadError::Answer(400, "malformed header".into()));
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _): &&(String, String)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    if header("transfer-encoding").is_some() {
        return Err(ReadError::Answer(
            501,
            "chunked request bodies are not supported; send Content-Length".into(),
        ));
    }
    let length = match header("content-length") {
        Some(v) => v
            .parse::<usize>()
            .map_err(|_| ReadError::Answer(400, "invalid Content-Length".into()))?,
        None => 0,
    };
    if length > MAX_BODY_BYTES {
        return Err(ReadError::Answer(413, "request body too large".into()));
    }
    let mut request = Request {
        method,
        path,
        headers,
        body: Vec::new(),
    };
    check(&request)?;
    let header = |name: &str| request.header(name);
    if length > 0
        && header("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
        && writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err()
    {
        return Err(ReadError::Gone);
    }
    // Grown as bytes arrive, so a large Content-Length alone holds no memory.
    let mut body = Vec::new();
    let read = (&mut reader)
        .take(length as u64)
        .read_to_end(&mut body)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                ReadError::Answer(408, "request body timed out".into())
            }
            _ => ReadError::Gone,
        })?;
    if read < length {
        return Err(ReadError::Gone);
    }
    request.body = body;
    Ok(request)
}

/// Reads from a socket, each read waiting only as long as is left before a
/// deadline for the whole request.
struct DeadlineReader<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

fn respond_json(writer: &mut TcpStream, status: u16, report: &JobReport) -> std::io::Result<()> {
    let body = serde_json::to_vec(report).unwrap_or_default();
    respond(writer, status, &[], &body)
}

fn respond(
    writer: &mut TcpStream,
    status: u16,
    extra: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        body.len()
    );
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    writer.write_all(head.as_bytes())?;
    writer.write_all(body)?;
    writer.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        499 => "Client Closed Request",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        507 => "Insufficient Storage",
        _ => "Unknown",
    }
}

/// Peeks at a connection while its job runs and sets the job's cancel flag
/// when the client closes or resets it. Stops (and is joined) on drop.
struct DisconnectWatch {
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DisconnectWatch {
    fn start(stream: &TcpStream, cancel: &Arc<AtomicBool>) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let thread = stream.try_clone().ok().and_then(|watch| {
            let done = Arc::clone(&done);
            let cancel = Arc::clone(cancel);
            std::thread::Builder::new()
                .name("rawmakase-http-watch".into())
                .spawn(move || watch_connection(&watch, &done, &cancel))
                .ok()
        });
        Self { done, thread }
    }
}

impl Drop for DisconnectWatch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // Returns within one POLL: the watcher's peek times out that often.
            let _ = thread.join();
        }
    }
}

fn watch_connection(stream: &TcpStream, done: &AtomicBool, cancel: &AtomicBool) {
    if stream.set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    let mut discard = [0u8; 4096];
    let mut stream = stream;
    while !done.load(Ordering::Relaxed) {
        match stream.read(&mut discard) {
            // The client closed its side.
            Ok(0) => {
                cancel.store(true, Ordering::Relaxed);
                return;
            }
            // Bytes past the request (a trailing CRLF, a pipelined request
            // this server will not answer): read and dropped, so a close
            // after them is still seen.
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            // Reset or otherwise broken.
            Err(_) => {
                cancel.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
}
