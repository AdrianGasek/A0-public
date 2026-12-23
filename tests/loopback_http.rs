use a0c::compile;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener},
    thread::{self, JoinHandle},
    time::Duration,
};

const SOURCE: &str = "record sample amount:i64
fn main x:sample -> sample
  ret x
end";
const WAIT: Duration = Duration::from_secs(1);

fn server(reply: String, expect_disconnect: bool) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "GET /sample HTTP/1.1\r\n");
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        stream.write_all(reply.as_bytes()).unwrap();
        if expect_disconnect {
            assert_eq!(stream.read(&mut [0]).unwrap(), 0);
        }
    });
    (addr, worker)
}

fn success(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn loopback_grant_reads_and_validates_one_typed_response() {
    let program = compile(SOURCE).unwrap();
    let (endpoint, worker) = server(success(r#"{"amount":9223372036854775807}"#), false);
    let grant = program
        .grant_loopback_http(endpoint, "/sample", WAIT)
        .unwrap();
    assert_eq!(
        grant.get(endpoint, "/sample", "sample", || false).unwrap(),
        json!({"amount":i64::MAX})
    );
    worker.join().unwrap();
}

#[test]
fn loopback_grant_rejects_ungranted_and_cancelled_requests_before_connecting() {
    let program = compile(SOURCE).unwrap();
    let expected = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    expected.set_nonblocking(true).unwrap();
    other.set_nonblocking(true).unwrap();
    let endpoint = expected.local_addr().unwrap();
    let grant = program
        .grant_loopback_http(endpoint, "/sample", WAIT)
        .unwrap();
    assert!(matches!(
        program.grant_loopback_http("192.0.2.1:80".parse().unwrap(), "/sample", WAIT),
        Err(e) if e["code"] == "E_CAPABILITY"
    ));
    assert_eq!(
        grant
            .get(other.local_addr().unwrap(), "/sample", "sample", || false)
            .unwrap_err()["code"],
        "E_CAPABILITY"
    );
    assert_eq!(
        grant
            .get(endpoint, "/other", "sample", || false)
            .unwrap_err()["code"],
        "E_CAPABILITY"
    );
    assert_eq!(
        grant
            .get(endpoint, "/sample", "sample", || true)
            .unwrap_err()["code"],
        "E_CANCELLED"
    );
    for listener in [expected, other] {
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn loopback_grant_does_not_follow_redirects() {
    let program = compile(SOURCE).unwrap();
    let next = TcpListener::bind("127.0.0.1:0").unwrap();
    next.set_nonblocking(true).unwrap();
    let (endpoint, worker) = server(
        format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{}/sample\r\nContent-Length: 0\r\n\r\n",
            next.local_addr().unwrap()
        ),
        false,
    );
    let grant = program
        .grant_loopback_http(endpoint, "/sample", WAIT)
        .unwrap();
    assert_eq!(
        grant
            .get(endpoint, "/sample", "sample", || false)
            .unwrap_err()["code"],
        "E_REDIRECT"
    );
    worker.join().unwrap();
    assert_eq!(
        next.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn loopback_grant_bounds_deadline_framing_body_and_json() {
    let program = compile(SOURCE).unwrap();
    for (reply, expect_disconnect, timeout, code) in [
        (String::new(), true, Duration::from_millis(200), "E_TIMEOUT"),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 65537\r\n\r\n".into(),
            true,
            WAIT,
            "E_LIMIT",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n0".into(),
            false,
            WAIT,
            "E_HTTP",
        ),
        (success("{]"), false, WAIT, "E_JSON"),
        (success(r#"{"amount":"wrong"}"#), false, WAIT, "E_TYPE"),
    ] {
        let (endpoint, worker) = server(reply, expect_disconnect);
        let grant = program
            .grant_loopback_http(endpoint, "/sample", timeout)
            .unwrap();
        assert_eq!(
            grant
                .get(endpoint, "/sample", "sample", || false)
                .unwrap_err()["code"],
            code
        );
        worker.join().unwrap();
    }
}
