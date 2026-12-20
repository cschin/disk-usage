//! The local web server's gate: transport-free checks run before the shared
//! handler. The server is local only. It binds 127.0.0.1 and nothing else
//! (the binary has no option to change that); this gate checks again:
//! - the peer must be a loopback address;
//! - Host must be `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS rebinding);
//! - Origin, when sent, must be this server; actions must send it;
//! - the key from the printed link works once: it is swapped for a separate
//!   random session token in an HttpOnly, SameSite=Strict cookie named for
//!   this port, and every later request must carry that cookie;
//! - actions are `POST /act` with the `X-DU: 1` header (blocks plain-form CSRF).

use std::io::Read;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::actions::{self, Act, Msg, Plan};
use crate::handler::{query_get, resp_with, text, Resp};
use crate::model::Model;

/// The only address the server ever listens on: loopback, any free port.
pub const BIND: ([u8; 4], u16) = ([127, 0, 0, 1], 0);

/// Cookie name prefix; the full name is `du_k_<port>`, so two servers never
/// overwrite each other's cookie. Browsers still send it to every port on
/// 127.0.0.1; that is why it holds a session token (never the printed key)
/// that dies with the server.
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

#[derive(Debug)]
pub struct Gate {
    pub port: u16,
    /// The one-time key in the printed link.
    pub key: String,
    /// The session token the cookie carries; never equal to the key.
    session: String,
    used: AtomicBool,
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
    pub fn new(port: u16) -> Result<Gate, String> {
        Ok(Gate { port, key: random_key()?, session: random_key()?, used: AtomicBool::new(false) })
    }

    #[doc(hidden)]
    pub fn with_keys(port: u16, key: &str, session: &str) -> Gate {
        Gate { port, key: key.into(), session: session.into(), used: AtomicBool::new(false) }
    }

    pub fn cookie_name(&self) -> String {
        format!("{COOKIE}_{}", self.port)
    }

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
        // The printed link: swap the key, once, for a session cookie, then drop it from the URL.
        if let Some(k) = query_get(r.query, "k") {
            if r.method != "GET" || r.path != "/" || !ct_eq(k.as_bytes(), self.key.as_bytes()) {
                return deny(403, "wrong key: open the link printed by diskmap serve");
            }
            if self.used.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
                return deny(403, "this link was already used: restart diskmap serve for a new one");
            }
            let mut resp = text(303, "see /");
            resp.headers.push(("Location", "/".into()));
            resp.headers.push(("Set-Cookie", format!("{}={}; Path=/; HttpOnly; SameSite=Strict", self.cookie_name(), self.session)));
            return Decision::Respond(resp);
        }
        let name = self.cookie_name();
        let has_key = r.cookie.and_then(|c| cookie_get(c, &name)).is_some_and(|v| ct_eq(v.as_bytes(), self.session.as_bytes()));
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
    // A fixed message: serde's error text can quote the request back.
    let msg: Msg = actions::parse(raw).map_err(|_| "bad message".to_string())?;
    match msg.act {
        Act::CspViolation => Ok(WebAct::Log(format!("CSP violation: {}", msg.detail.chars().take(300).collect::<String>()))),
        Act::JsError => Ok(WebAct::Log(format!("page error: {}", msg.detail.chars().take(300).collect::<String>()))),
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
        let g = Gate::with_keys(5000, "k1", "s1");
        let c = Some("du_k_5000=s1");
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
    fn key_works_once_and_is_not_the_session() {
        let g = Gate::with_keys(5000, "k1", "s1");
        let mut r = req("127.0.0.1", "127.0.0.1:5000", None);
        r.query = "k=k1";
        let Decision::Respond(first) = g.check(&r) else { panic!() };
        assert_eq!(first.status, 303);
        let sc = first.headers.iter().find(|(k, _)| *k == "Set-Cookie").unwrap();
        assert_eq!(sc.1, "du_k_5000=s1; Path=/; HttpOnly; SameSite=Strict");
        let Decision::Respond(again) = g.check(&r) else { panic!() };
        assert_eq!(again.status, 403, "the link is single-use");
        // the key itself is not a valid cookie; nor is the right token under another port's name
        for c in ["du_k_5000=k1", "du_k=s1", "du_k_5001=s1"] {
            assert!(matches!(g.check(&req("127.0.0.1", "127.0.0.1:5000", Some(c))), Decision::Respond(x) if x.status == 403), "{c}");
        }
        assert_eq!(g.check(&req("127.0.0.1", "127.0.0.1:5000", Some("du_k_5000=s1"))), Decision::Serve);
        // real gates: key and session differ
        let g = Gate::new(1).unwrap();
        assert_ne!(g.key, g.session);
    }

    #[test]
    fn hosts_and_origins_match_exactly() {
        let g = Gate::with_keys(5000, "k1", "s1");
        let c = Some("du_k_5000=s1");
        for h in ["LOCALHOST:5000", "localhost.:5000", "127.0.0.1.:5000", "[::1]:5000", "127.0.0.1:05000", "127.0.0.1:5000 ", "0x7f.1:5000"] {
            assert!(matches!(g.check(&req("127.0.0.1", h, c)), Decision::Respond(x) if x.status == 421), "{h:?}");
        }
        for o in ["null", "http://127.0.0.1:5001", "https://127.0.0.1:5000", "http://127.0.0.1:5000/", ""] {
            let mut r = req("127.0.0.1", "127.0.0.1:5000", c);
            r.origin = Some(o);
            assert!(matches!(g.check(&r), Decision::Respond(x) if x.status == 403), "{o:?}");
        }
    }

    #[test]
    fn bad_messages_do_not_echo_input() {
        let e = web_plan(None, br#"{"act":"<script>evil"}"#, "com.apple.Terminal").unwrap_err();
        assert_eq!(e, "bad message");
    }

    #[test]
    fn bind_is_loopback_only() {
        assert!(IpAddr::from(BIND.0).is_loopback());
        assert_eq!(BIND.1, 0, "a random free port");
    }
}
