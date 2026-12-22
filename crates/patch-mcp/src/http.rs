//! Just enough HTTP/1.1 for [`crate::remote`]: one bounded request per
//! connection, read against a deadline. The HTTPS proxy in front (a tunnel)
//! is the only one that connects.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const HEAD_LIMIT: usize = 16 << 10;
const BODY_LIMIT: usize = 256 << 10;
/// A whole request arrives within this, however slowly it is sent.
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Default, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v)
    }
}

/// Every read gets what is left of the deadline.
struct Timed<'a>(&'a TcpStream, Instant);

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        (&mut &*self.0).read(buf)
    }
}

pub fn read(stream: &TcpStream) -> Result<Request, u16> {
    parse(BufReader::new(Timed(stream, Instant::now() + DEADLINE)))
}

/// `Err` is the status to answer with.
fn parse(mut input: impl BufRead) -> Result<Request, u16> {
    let mut head = 0;
    let mut line = || -> Result<String, u16> {
        let mut l = Vec::new();
        input.by_ref().take((HEAD_LIMIT - head + 1) as u64).read_until(b'\n', &mut l).map_err(|_| 408u16)?;
        head += l.len();
        if head > HEAD_LIMIT {
            return Err(431);
        }
        let l = String::from_utf8(l).map_err(|_| 400u16)?;
        Ok(l.strip_suffix("\r\n").ok_or(400u16)?.to_string())
    };
    let first = line()?;
    let mut words = first.split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1"), None) = (words.next(), words.next(), words.next(), words.next()) else {
        return Err(400);
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut r = Request { method: method.into(), path: path.into(), query: query.into(), ..Default::default() };
    loop {
        let l = line()?;
        if l.is_empty() {
            break;
        }
        let (k, v) = l.split_once(':').ok_or(400u16)?;
        let k = k.to_ascii_lowercase();
        // Said twice, each reader could believe another one.
        if ["host", "content-length", "authorization", "origin", "content-type"].contains(&&*k) && r.headers.iter().any(|(n, _)| *n == k) {
            return Err(400);
        }
        r.headers.push((k, v.trim().into()));
    }
    let length = match (r.header("transfer-encoding"), r.header("content-length")) {
        ("", "") => 0,
        ("", n) if n.bytes().all(|b| b.is_ascii_digit()) => n.parse().map_err(|_| 413u16)?,
        // Tunnels may pass a body on in chunks.
        (t, "") if t.eq_ignore_ascii_case("chunked") => {
            r.body = chunked(&mut input)?;
            return Ok(r);
        }
        _ => return Err(400),
    };
    if length > BODY_LIMIT {
        return Err(413);
    }
    r.body = vec![0; length];
    input.read_exact(&mut r.body).map_err(|_| 408u16)?;
    Ok(r)
}

fn chunked(input: &mut impl BufRead) -> Result<Vec<u8>, u16> {
    let mut body = Vec::new();
    loop {
        let mut l = String::new();
        input.by_ref().take(64).read_line(&mut l).map_err(|_| 408u16)?;
        let size = l.strip_suffix("\r\n").and_then(|l| usize::from_str_radix(l.split(';').next()?, 16).ok()).ok_or(400u16)?;
        if size > BODY_LIMIT - body.len() {
            return Err(413);
        }
        let at = body.len();
        body.resize(at + size, 0);
        input.read_exact(&mut body[at..]).map_err(|_| 408u16)?;
        let mut end = [0; 2];
        input.read_exact(&mut end).map_err(|_| 408u16)?;
        if end != *b"\r\n" {
            return Err(400);
        }
        if size == 0 {
            return Ok(body);
        }
    }
}

/// `extra`: header lines, each ending in CRLF.
pub fn respond(mut stream: &TcpStream, code: u16, kind: &str, extra: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        303 => "See Other",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    stream.set_write_timeout(Some(DEADLINE))?;
    let kind = if kind.is_empty() { String::new() } else { format!("Content-Type: {kind}\r\n") };
    stream.write_all(
        format!(
            "HTTP/1.1 {code} {reason}\r\n{kind}Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nStrict-Transport-Security: max-age=31536000\r\n{extra}\r\n",
            body.len()
        )
        .as_bytes(),
    )?;
    stream.write_all(body)
}

/// The value of `key` in a query or a form; `None` when missing, given twice
/// or not text.
pub fn field(form: &str, key: &str) -> Option<String> {
    let mut found = form.split('&').filter_map(|p| p.split_once('=')).filter(|(k, _)| *k == key);
    let (_, v) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let (b, mut out, mut i) = (v.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        out.push(match b[i] {
            b'+' => b' ',
            b'%' => {
                let hex = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
                i += 2;
                u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
            }
            c => c,
        });
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// A value in a query.
pub fn encode(v: &str) -> String {
    v.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_read_within_bounds() {
        let r = parse(&b"POST /mcp?a=1 HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\nhi"[..]).unwrap();
        assert_eq!((&*r.path, &*r.query, r.header("host"), &*r.body), ("/mcp", "a=1", "x", &b"hi"[..]));
        let r = parse(&b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n"[..]).unwrap();
        assert_eq!(r.body, b"hi");
        for (bad, code) in [
            ("nonsense\r\n\r\n", 400),
            ("GET / HTTP/1.0\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nContent-Length: +2\r\n\r\nhi", 400),
            ("POST / HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n", 413),
            ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nfffffff\r\n", 413),
            ("POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nhi", 408),
        ] {
            assert_eq!(parse(bad.as_bytes()).unwrap_err(), code, "{bad}");
        }
        assert_eq!(parse(format!("GET / HTTP/1.1\r\nA: {}", "x".repeat(HEAD_LIMIT)).as_bytes()).unwrap_err(), 431);
    }

    #[test]
    fn forms_are_decoded_and_never_guessed() {
        assert_eq!(field("a=1&b=x%20y+z", "b").as_deref(), Some("x y z"));
        assert_eq!(field("a=1&a=2", "a"), None);
        assert_eq!(field("a=%zz", "a"), None);
        assert_eq!(field("a=%+1", "a"), None);
        assert_eq!(field(&format!("a={}", encode("é&=/ ?")), "a").as_deref(), Some("é&=/ ?"));
    }
}
