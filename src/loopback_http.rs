use super::*;
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};

const HEADER_LIMIT: usize = 4096;
const BODY_LIMIT: usize = 65_536;
const DEADLINE_LIMIT: Duration = Duration::from_secs(2);
const IO_SLICE: Duration = Duration::from_millis(50);

/// A host grant for one fixed loopback HTTP resource.
pub struct LoopbackHttp<'a> {
    program: &'a Program,
    endpoint: SocketAddr,
    path: String,
    timeout: Duration,
}

impl Program {
    /// Grant one explicit numeric loopback address, port and origin-form path.
    pub fn grant_loopback_http(
        &self,
        endpoint: SocketAddr,
        path: &str,
        timeout: Duration,
    ) -> Result<LoopbackHttp<'_>> {
        if !endpoint.ip().is_loopback()
            || endpoint.port() == 0
            || !path.starts_with('/')
            || path.starts_with("//")
            || path.len() > 256
            || !path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
        {
            return Err(error("E_CAPABILITY", 0, "invalid loopback HTTP grant"));
        }
        if timeout.is_zero() || timeout > DEADLINE_LIMIT {
            return Err(error(
                "E_LIMIT",
                0,
                "HTTP deadline must be between zero and two seconds",
            ));
        }
        Ok(LoopbackHttp {
            program: self,
            endpoint,
            path: path.into(),
            timeout,
        })
    }
}

impl LoopbackHttp<'_> {
    /// Perform one read-only request and decode its response as a checked A0 type.
    pub fn get(
        &self,
        endpoint: SocketAddr,
        path: &str,
        ty: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value> {
        if endpoint != self.endpoint || path != self.path {
            return Err(error("E_CAPABILITY", 0, "ungranted HTTP resource"));
        }
        // Reject an unknown result type without contacting the fixture.
        parse::ty(ty, ty, 0, &self.program.records, &self.program.enums)?;
        let deadline = Instant::now() + self.timeout;
        if cancelled() {
            return Err(error("E_CANCELLED", 0, "HTTP request cancelled"));
        }
        let mut socket =
            TcpStream::connect_timeout(&endpoint, self.timeout).map_err(network_error)?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {endpoint}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
        );
        let mut sent = 0;
        while sent < request.len() {
            let size = with_deadline(deadline, &cancelled, |wait| {
                socket.set_write_timeout(Some(wait))?;
                socket.write(&request.as_bytes()[sent..])
            })?;
            if size == 0 {
                return Err(error("E_HTTP", 0, "HTTP request write ended early"));
            }
            sent += size;
        }
        let mut read = |bytes: &mut [u8]| {
            with_deadline(deadline, &cancelled, |wait| {
                socket.set_read_timeout(Some(wait))?;
                socket.read(bytes)
            })
        };
        let mut received = Vec::new();
        let mut chunk = [0; 1024];
        let header_end = loop {
            if let Some(end) = received.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                break end;
            }
            let space = (HEADER_LIMIT - received.len()).min(chunk.len());
            if space == 0 {
                return Err(error("E_LIMIT", 0, "HTTP header limit exceeded"));
            }
            let n = read(&mut chunk[..space])?;
            if n == 0 {
                return Err(error("E_HTTP", 0, "HTTP headers ended early"));
            }
            received.extend_from_slice(&chunk[..n]);
        };
        let length = body_length(&received[..header_end])?;
        let start = header_end + 4;
        received.truncate(start + length);
        while received.len() < start + length {
            let room = (start + length - received.len()).min(chunk.len());
            let n = read(&mut chunk[..room])?;
            if n == 0 {
                return Err(error("E_HTTP", 0, "HTTP body ended early"));
            }
            received.extend_from_slice(&chunk[..n]);
        }
        if cancelled() {
            return Err(error("E_CANCELLED", 0, "HTTP request cancelled"));
        }
        if Instant::now() >= deadline {
            return Err(error("E_TIMEOUT", 0, "HTTP deadline exceeded"));
        }
        let raw = std::str::from_utf8(&received[start..]).map_err(|e| error("E_UTF8", 0, e))?;
        self.program.decode_json(ty, raw)
    }
}

fn body_length(header: &[u8]) -> Result<usize> {
    let bad = || error("E_HTTP", 0, "invalid HTTP response framing");
    let header = std::str::from_utf8(header).map_err(|_| bad())?;
    let mut lines = header.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let mut parts = status.splitn(3, ' ');
    if !matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(bad());
    }
    let code = parts
        .next()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(bad)?;
    if (300..400).contains(&code) {
        return Err(error("E_REDIRECT", 0, "loopback redirects are disabled"));
    }
    if code != 200 {
        return Err(error("E_HTTP", 0, format!("HTTP response status {code}")));
    }
    let mut length = None;
    for line in lines {
        let (key, value) = line.split_once(':').ok_or_else(bad)?;
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !value.bytes().all(|b| matches!(b, b'\t' | b' '..=b'~'))
            || key.eq_ignore_ascii_case("transfer-encoding")
            || key.eq_ignore_ascii_case("content-encoding")
        {
            return Err(bad());
        }
        if key.eq_ignore_ascii_case("content-length") {
            let value = value.trim_matches([' ', '\t']);
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            let bytes = value
                .parse::<usize>()
                .map_err(|_| error("E_LIMIT", 0, "HTTP body limit exceeded"))?;
            if bytes > BODY_LIMIT {
                return Err(error("E_LIMIT", 0, "HTTP body limit exceeded"));
            }
            length = Some(bytes);
        }
    }
    length.ok_or_else(bad)
}

fn with_deadline<T>(
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
    mut operation: impl FnMut(Duration) -> io::Result<T>,
) -> Result<T> {
    loop {
        if cancelled() {
            return Err(error("E_CANCELLED", 0, "HTTP request cancelled"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(error("E_TIMEOUT", 0, "HTTP deadline exceeded"));
        }
        match operation(remaining.min(IO_SLICE)) {
            Ok(value) => return Ok(value),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(network_error(e)),
        }
    }
}

fn network_error(e: io::Error) -> Value {
    let code = if matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        "E_TIMEOUT"
    } else {
        "E_HTTP"
    };
    error(code, 0, e)
}
