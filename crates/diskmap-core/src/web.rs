//! The local web server's gate: transport-free checks run before the shared
//! handler. The server is local only. It binds 127.0.0.1 and nothing else
//! (the binary has no option to change that); this gate checks again:
//! - the peer must be a loopback address;
//! - Host must be `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS rebinding);
//! - Origin, when sent, must be this server; actions must send it;
//! - the key from the printed link is swapped once for an HttpOnly,
//!   SameSite=Strict cookie, and every later request must carry that cookie;
//! - actions are `POST /act` with the `X-DU: 1` header (blocks plain-form CSRF).

use std::io::Read;
use std::net::IpAddr;

use crate::actions::{self, Act, Msg, Plan};
use crate::handler::{query_get, resp_with, text, Resp};
use crate::model::Model;

/// The only address the server ever listens on: loopback, any free port.
pub const BIND: ([u8; 4], u16) = ([127, 0, 0, 1], 0);

pub const COOKIE: &str = "du_k";

/// A fresh 128-bit key, hex. Fails rather than fall back to a guessable value.
pub fn random_key() -> Result<String, String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("cannot read /dev/urandom: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Equal without an early exit on the first differing byte.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Clone, Debug)]
pub struct Gate {
    pub port: u16,
    pub key: String,
}

#[derive(Clone, Copy, Debug)]
pub struct WebReq<'a> {
    pub peer: IpAddr,
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub cookie: Option<&'a str>,
    pub x_du: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    /// Pass to the shared handler.
    Serve,
    /// An action: parse the body with [`web_plan`].
    Act,
    /// Answer now (refusal, or the key-for-cookie redirect).
    Respond(Resp),
}

fn cookie_get<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
    cookie.split(';').map(str::trim).find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

impl Gate {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?k={}", self.port, self.key)
    }

    fn host_ok(&self, h: &str) -> bool {
        h == format!("127.0.0.1:{}", self.port) || h == format!("localhost:{}", self.port)
    }

    fn origin_ok(&self, o: &str) -> bool {
        o == format!("http://127.0.0.1:{}", self.port) || o == format!("http://localhost:{}", self.port)
    }

    pub fn check(&self, r: &WebReq) -> Decision {
        let deny = |status: u16, msg: &str| Decision::Respond(text(status, msg));
        if !r.peer.is_loopback() {
            return deny(403, "this server answers this Mac only");
        }
        if !r.host.is_some_and(|h| self.host_ok(h)) {
            return deny(421, "wrong host");
        }
        if r.origin.is_some_and(|o| !self.origin_ok(o)) {
            return deny(403, "wrong origin");
        }
        // The printed link: swap the key for a cookie, then drop it from the URL.
        if let Some(k) = query_get(r.query, "k") {
            if r.method != "GET" || r.path != "/" || !ct_eq(k.as_bytes(), self.key.as_bytes()) {
                return deny(403, "wrong key: open the link printed by diskmap serve");
            }
            let mut resp = text(303, "see /");
            resp.headers.push(("Location", "/".into()));
            resp.headers.push(("Set-Cookie", format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Strict", self.key)));
            return Decision::Respond(resp);
        }
        let has_key = r.cookie.and_then(|c| cookie_get(c, COOKIE)).is_some_and(|v| ct_eq(v.as_bytes(), self.key.as_bytes()));
        if !has_key {
            return deny(403, "no key: open the link printed by diskmap serve");
        }
        if r.path == "/act" {
            if r.method != "POST" {
                return deny(405, "method not allowed");
            }
            if r.x_du != Some("1") || !r.origin.is_some_and(|o| self.origin_ok(o)) {
                return deny(403, "refused: not sent by the page");
            }
            return Decision::Act;
        }
        Decision::Serve
    }
}

/// What the web page may ask for. Measuring is app-only; app commands are refused.
#[derive(Debug, PartialEq)]
pub enum WebAct {
    Run(Plan),
    /// A CSP violation report: log it (escaped) and answer 204.
    Log(String),
}

pub fn web_plan(m: Option<&Model>, body: &[u8], terminal: &str) -> Result<WebAct, String> {
    let raw = std::str::from_utf8(body).map_err(|_| "bad message: not UTF-8".to_string())?;
    let msg: Msg = actions::parse(raw)?;
    match msg.act {
        Act::CspViolation => Ok(WebAct::Log(msg.detail.chars().take(300).collect())),
        Act::Terminal | Act::Finder | Act::CopyPath | Act::CopyCd => {
            let m = m.ok_or("no snapshot: reload")?;
            actions::plan(m, &msg, terminal).map(WebAct::Run)
        }
        _ => Err("not available in the web view: use the app".into()),
    }
}

/// A plain answer for an action, with the usual headers.
pub fn act_reply(status: u16, msg: &str) -> Resp {
    resp_with(status, "text/plain; charset=utf-8", msg.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert!(!ct_eq(b"", b"a"));
    }

    #[test]
    fn keys_are_random_hex() {
        let (a, b) = (random_key().unwrap(), random_key().unwrap());
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    fn req<'a>(peer: &str, host: &'a str, cookie: Option<&'a str>) -> WebReq<'a> {
        WebReq { peer: peer.parse().unwrap(), method: "GET", path: "/", query: "", host: Some(host), origin: None, cookie, x_du: None }
    }

    #[test]
    fn peer_must_be_loopback() {
        let g = Gate { port: 5000, key: "k1".into() };
        let c = Some("du_k=k1");
        assert_eq!(g.check(&req("127.0.0.1", "127.0.0.1:5000", c)), Decision::Serve);
        assert_eq!(g.check(&req("::1", "localhost:5000", c)), Decision::Serve);
        for peer in ["192.168.1.5", "10.0.0.2", "8.8.8.8", "fe80::1", "::ffff:192.168.1.5"] {
            let Decision::Respond(r) = g.check(&req(peer, "127.0.0.1:5000", c)) else { panic!("{peer} served") };
            assert_eq!(r.status, 403, "{peer}");
        }
        // a missing Host is refused too
        let mut r = req("127.0.0.1", "", c);
        r.host = None;
        assert!(matches!(g.check(&r), Decision::Respond(x) if x.status == 421));
    }

    #[test]
    fn cookie_parsing_is_exact() {
        assert_eq!(cookie_get("a=1; du_k=xyz; b=2", COOKIE), Some("xyz"));
        assert_eq!(cookie_get("xdu_k=xyz", COOKIE), None);
        assert_eq!(cookie_get("du_k2=xyz", COOKIE), None);
    }

    #[test]
    fn bind_is_loopback_only() {
        assert!(IpAddr::from(BIND.0).is_loopback());
        assert_eq!(BIND.1, 0, "a random free port");
    }
}
