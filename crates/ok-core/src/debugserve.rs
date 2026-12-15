//! The debug-log build's small HTTP server, on the TV's loopback only. Octane for Twitch served `/debug/log` and
//! `/debug/status` from its HLS proxy; Kick plays without a proxy, so they get a server of their own: GET only, one
//! connection at a time, closed after each answer.
//!
//! - `/debug/log`: the app's last log lines (text).
//! - `/debug/status`: the app's status of the last second (JSON).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

/// What an address answers, made when it is asked.
pub type Reader = Arc<dyn Fn() -> String + Send + Sync>;

/// The longest request read (its line and headers).
const MAX_REQUEST: usize = 8 * 1024;

pub struct DebugServer {
    pub port: u16,
}

impl DebugServer {
    /// Listens on the first free port of `ports` on 127.0.0.1 and answers on a thread of its own.
    pub fn start(ports: std::ops::Range<u16>, log: Reader, status: Reader) -> std::io::Result<DebugServer> {
        let mut last = std::io::Error::new(std::io::ErrorKind::AddrInUse, "no port to try");
        for port in ports {
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(l) => {
                    std::thread::Builder::new().name("ok-debug".into()).spawn(move || {
                        for s in l.incoming().flatten() {
                            let _ = answer(s, &log, &status);
                        }
                    })?;
                    return Ok(DebugServer { port });
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

/// The status line, type and body for a request line (`GET /debug/log HTTP/1.1`).
pub fn route(request_line: &str, log: &Reader, status: &Reader) -> (&'static str, &'static str, String) {
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    if !matches!(method, "GET" | "HEAD") {
        return ("405 Method Not Allowed", "text/plain", "GET only\n".into());
    }
    match path.split('?').next().unwrap_or("") {
        "/debug/log" => ("200 OK", "text/plain; charset=utf-8", log()),
        "/debug/status" => ("200 OK", "application/json", status()),
        _ => ("404 Not Found", "text/plain", "not found\n".into()),
    }
}

fn answer(mut s: TcpStream, log: &Reader, status: &Reader) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.by_ref().take(MAX_REQUEST as u64).read_line(&mut line)?;
    // The headers are read and dropped (up to MAX_REQUEST in all).
    let mut read = line.len();
    loop {
        let mut h = String::new();
        let n = r.by_ref().take((MAX_REQUEST - read.min(MAX_REQUEST)) as u64).read_line(&mut h)?;
        read += n;
        if n == 0 || h == "\r\n" || h == "\n" || read >= MAX_REQUEST {
            break;
        }
    }
    let (code, ctype, body) = route(&line, log, status);
    let head = line.starts_with("HEAD ");
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n", body.len())?;
    if !head {
        s.write_all(body.as_bytes())?;
    }
    s.flush()
}

#[cfg(test)]
mod tests {
    use super::*;


    fn readers() -> (Reader, Reader) {
        (Arc::new(|| "12:00:00.000 line one\n".to_string()), Arc::new(|| r#"{"screen":"Home"}"#.to_string()))
    }

    #[test]
    fn routes() {
        let (l, st) = readers();
        assert_eq!(route("GET /debug/log HTTP/1.1\r\n", &l, &st), ("200 OK", "text/plain; charset=utf-8", "12:00:00.000 line one\n".into()));
        assert_eq!(route("GET /debug/status?x=1 HTTP/1.1", &l, &st).2, r#"{"screen":"Home"}"#);
        assert_eq!(route("GET /live.m3u8 HTTP/1.1", &l, &st).0, "404 Not Found");
        assert_eq!(route("POST /debug/log HTTP/1.1", &l, &st).0, "405 Method Not Allowed");
        assert_eq!(route("", &l, &st).0, "405 Method Not Allowed");
    }

    fn get(port: u16, path: &str) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(c, "GET {path} HTTP/1.1\r\nHost: tv\r\n\r\n").unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn serves_on_loopback_and_takes_the_next_free_port() {
        let (l, st) = readers();
        let a = DebugServer::start(18_189..18_199, l.clone(), st.clone()).unwrap();
        let b = DebugServer::start(a.port..18_199, l, st).unwrap();
        assert!(b.port > a.port, "the first port is taken");
        let r = get(a.port, "/debug/log");
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n") && r.ends_with("line one\n"), "{r}");
        let r = get(b.port, "/debug/status");
        assert!(r.contains("application/json") && r.ends_with(r#"{"screen":"Home"}"#), "{r}");
        assert!(get(a.port, "/nope").starts_with("HTTP/1.1 404"));
    }
}
