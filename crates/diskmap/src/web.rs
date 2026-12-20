//! `diskmap serve`: the page in your own browser, served on 127.0.0.1 only.
//! A thin axum adapter: the gate (`diskmap_core::web`) checks peer, Host,
//! Origin and key; the shared handler serves pages; actions are checked by
//! `diskmap_core::actions` and run with `/usr/bin/open` (no shell).

use std::ffi::OsString;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::response::Response;
use axum::Router;
use diskmap_core::actions::{Plan, MAX_MSG, OPEN};
use diskmap_core::handler::{handle, Req, Resp};
use diskmap_core::model::Model;
use diskmap_core::render::Mode;
use diskmap_core::snapshot::Snapshot;
use diskmap_core::web::{act_reply, web_plan, Decision, Gate, WebAct, WebReq, BIND};

use crate::store;

const TERMINAL: &str = "com.apple.Terminal";

/// Runs what an action plans. The real one calls `open` and `pbcopy`; tests record.
pub trait Runner: Send + Sync + 'static {
    fn open(&self, args: Vec<OsString>);
    fn copy(&self, bytes: Vec<u8>) -> Result<(), String>;
}

struct System;
impl Runner for System {
    fn open(&self, args: Vec<OsString>) {
        std::thread::spawn(move || {
            match Command::new(OPEN).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                Ok(mut c) => {
                    let _ = c.wait();
                }
                Err(e) => eprintln!("diskmap: cannot run {OPEN}: {e}"),
            }
        });
    }
    fn copy(&self, bytes: Vec<u8>) -> Result<(), String> {
        let mut c = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        c.stdin.take().ok_or("no stdin")?.write_all(&bytes).map_err(|e| e.to_string())?;
        c.wait().map_err(|e| e.to_string())?;
        Ok(())
    }
}

pub struct Srv {
    pub gate: Gate,
    pub model: Option<Arc<Model>>,
    pub runner: Arc<dyn Runner>,
}

fn to_response(r: Resp) -> Response {
    let mut b = Response::builder().status(r.status);
    for (k, v) in r.headers {
        b = b.header(k, v);
    }
    b.body(Body::from(r.body)).unwrap_or_else(|_| {
        // Never answer without the security headers, even if building failed.
        let fallback = act_reply(500, "internal error");
        let mut resp = Response::new(Body::from(fallback.body));
        *resp.status_mut() = axum::http::StatusCode::INTERNAL_SERVER_ERROR;
        for (k, v) in fallback.headers {
            if let Ok(v) = axum::http::HeaderValue::from_str(&v) {
                resp.headers_mut().insert(k, v);
            }
        }
        resp
    })
}

/// Headers the gate reads; a request repeating any of them is refused, so the
/// gate never checks one copy while something else reads another.
const SINGLE: [&str; 4] = ["host", "origin", "cookie", "x-du"];

async fn any(State(s): State<Arc<Srv>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if SINGLE.iter().any(|n| parts.headers.get_all(*n).iter().count() > 1) {
        return to_response(act_reply(400, "repeated header"));
    }
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok());
    let (method, path, query) = (parts.method.as_str(), parts.uri.path(), parts.uri.query().unwrap_or(""));
    let wr = WebReq { peer: peer.ip(), method, path, query, host: h("host"), origin: h("origin"), cookie: h("cookie"), x_du: h("x-du") };
    match s.gate.check(&wr) {
        Decision::Respond(r) => to_response(r),
        Decision::Serve => to_response(handle(s.model.as_deref(), Mode::Web, &Req { method, path, query })),
        Decision::Act => {
            let Ok(bytes) = to_bytes(body, MAX_MSG).await else { return to_response(act_reply(413, "message too long")) };
            let r = match web_plan(s.model.as_deref(), &bytes, TERMINAL) {
                Ok(WebAct::Log(d)) => {
                    eprintln!("diskmap: CSP violation: {}", d.escape_debug());
                    act_reply(204, "")
                }
                Ok(WebAct::Run(Plan::Open(args))) => {
                    s.runner.open(args);
                    act_reply(200, "Done")
                }
                Ok(WebAct::Run(Plan::Copy(b))) => {
                    let runner = s.runner.clone();
                    match tokio::task::spawn_blocking(move || runner.copy(b)).await {
                        Ok(Ok(())) => act_reply(200, "Copied"),
                        Ok(Err(e)) => act_reply(500, &format!("Copy failed: {e}")),
                        Err(_) => act_reply(500, "Copy failed"),
                    }
                }
                Err(e) if e.contains("snapshot changed") => act_reply(409, &e),
                Err(e) => act_reply(400, &e),
            };
            to_response(r)
        }
    }
}

pub fn router(srv: Arc<Srv>) -> Router {
    Router::new().fallback(any).with_state(srv)
}

/// Bind 127.0.0.1 on a free port. There is deliberately no way to choose
/// another address: the server answers this Mac only.
fn bind() -> Result<std::net::TcpListener, String> {
    let l = std::net::TcpListener::bind(SocketAddr::from(BIND)).map_err(|e| format!("cannot listen on 127.0.0.1: {e}"))?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(l)
}

/// Serve on a listener until the process ends.
async fn serve_on(l: std::net::TcpListener, srv: Arc<Srv>) -> Result<(), String> {
    let l = tokio::net::TcpListener::from_std(l).map_err(|e| e.to_string())?;
    axum::serve(l, router(srv).into_make_service_with_connect_info::<SocketAddr>()).await.map_err(|e| e.to_string())
}

pub fn run(snapshot: Option<PathBuf>) -> Result<(), String> {
    let path = match snapshot {
        Some(p) => Some(p),
        None => store::latest(),
    };
    let model = match &path {
        Some(p) => Some(Arc::new(Model::new(Snapshot::load(p)?))),
        None => None,
    };
    let l = bind()?;
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    let gate = Gate::new(port)?;
    match &path {
        Some(p) => eprintln!("diskmap: serving {}", p.display()),
        None => eprintln!("diskmap: no snapshot yet: run `diskmap measure` or the app first"),
    }
    println!("Open this link (this Mac only; Ctrl-C stops the server):\n  {}", gate.url());
    let srv = Arc::new(Srv { gate, model, runner: Arc::new(System) });
    let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().map_err(|e| e.to_string())?;
    rt.block_on(serve_on(l, srv))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskmap_core::rules::Rules;
    use diskmap_core::snapshot::{from_measure, Volume};
    use diskmap_core::walk::{measure, Options};
    use std::io::Read;
    use std::net::TcpStream;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    struct Recorder {
        opens: Mutex<Vec<Vec<OsString>>>,
        copies: Mutex<Vec<Vec<u8>>>,
    }
    impl Runner for Recorder {
        fn open(&self, args: Vec<OsString>) {
            self.opens.lock().unwrap().push(args);
        }
        fn copy(&self, bytes: Vec<u8>) -> Result<(), String> {
            self.copies.lock().unwrap().push(bytes);
            Ok(())
        }
    }
    struct ArcRec(Arc<Recorder>);
    impl Runner for ArcRec {
        fn open(&self, a: Vec<OsString>) {
            self.0.open(a)
        }
        fn copy(&self, b: Vec<u8>) -> Result<(), String> {
            self.0.copy(b)
        }
    }

    struct Fixture {
        home: PathBuf,
        port: u16,
        key: String,
        session: String,
        gen: String,
        dir_id: String,
        rec: Arc<Recorder>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    fn start(tag: &str) -> Fixture {
        let home = std::env::temp_dir().join(format!("diskmap-web-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("big")).unwrap();
        std::fs::write(home.join("big/f.bin"), vec![1u8; 300_000]).unwrap();
        let home = home.canonicalize().unwrap();
        let o = Options { max_depth: None, min_node: 64 << 10, min_candidate: 64 << 10, one_device: true, skip: vec![], progress_every: Duration::ZERO };
        let m = measure(&home, &Rules::for_home(&home), &o, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let model = Model::new(from_measure(&home, &o, &m, 0, 0, Volume { total: 1 << 40, free: 1 << 39 }, Duration::ZERO));
        let dir_id = format!("n{}", model.find_dir(&home.join("big")).expect("big has a node"));
        let gen = model.generation().to_owned();
        let l = bind().unwrap();
        let port = l.local_addr().unwrap().port();
        let key = diskmap_core::web::random_key().unwrap();
        let session = diskmap_core::web::random_key().unwrap();
        let rec = Arc::new(Recorder::default());
        let srv = Arc::new(Srv { gate: Gate::with_keys(port, &key, &session), model: Some(Arc::new(model)), runner: Arc::new(ArcRec(rec.clone())) });
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
            let _ = rt.block_on(serve_on(l, srv));
        });
        Fixture { home, port, key, session, gen, dir_id, rec }
    }

    /// One raw HTTP/1.1 request; returns (status, head, body).
    fn http(port: u16, method: &str, target: &str, headers: &[(&str, String)], body: &str) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut req = format!("{method} {target} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, head.to_ascii_lowercase(), body.to_owned())
    }

    impl Fixture {
        fn host(&self) -> (&'static str, String) {
            ("Host", format!("127.0.0.1:{}", self.port))
        }
        fn cookie(&self) -> (&'static str, String) {
            ("Cookie", format!("other=1; du_k_{}={}", self.port, self.session))
        }
        fn origin(&self) -> (&'static str, String) {
            ("Origin", format!("http://127.0.0.1:{}", self.port))
        }
        fn get(&self, target: &str, extra: &[(&str, String)]) -> (u16, String, String) {
            let mut h = vec![self.host()];
            h.extend_from_slice(extra);
            http(self.port, "GET", target, &h, "")
        }
        fn act(&self, headers: &[(&str, String)], act: &str) -> (u16, String, String) {
            let body = format!(r#"{{"act":"{act}","id":"{}","snap":"{}"}}"#, self.dir_id, self.gen);
            http(self.port, "POST", "/act", headers, &body)
        }
        fn good(&self) -> Vec<(&'static str, String)> {
            vec![self.host(), self.cookie(), self.origin(), ("X-DU", "1".into()), ("Content-Type", "application/json".into())]
        }
    }

    #[test]
    fn key_is_exchanged_for_a_strict_cookie() {
        let f = start("key");
        assert_eq!(f.get("/", &[]).0, 403, "no key, no cookie");
        assert_eq!(f.get("/?k=0000", &[]).0, 403, "wrong key");
        assert_eq!(f.get("/assets/ui.js", &[]).0, 403, "assets need the key too");
        let (st, head, _) = f.get(&format!("/?k={}", f.key), &[]);
        assert_eq!(st, 303);
        assert!(head.contains("location: /\r\n") || head.ends_with("location: /"), "{head}");
        assert!(head.contains(&format!("set-cookie: du_k_{}={}; path=/; httponly; samesite=strict", f.port, f.session)), "{head}");
        assert!(head.contains("content-security-policy: default-src 'none'") && head.contains("x-content-type-options: nosniff"), "303 carries the headers: {head}");
        let (st, head, _) = f.get(&format!("/?k={}", f.key), &[]);
        assert_eq!(st, 403, "the printed link works once");
        assert!(head.contains("content-security-policy: default-src 'none'"), "403 carries the headers");
        let as_cookie = ("Cookie", format!("du_k_{}={}", f.port, f.key));
        assert_eq!(f.get("/", &[as_cookie]).0, 403, "the key is not a session");
        let (st, head, body) = f.get("/", &[f.cookie()]);
        assert_eq!(st, 200);
        assert!(head.contains("content-security-policy: default-src 'none'"), "{head}");
        assert!(head.contains("cache-control: no-store") && head.contains("x-content-type-options: nosniff"));
        assert!(body.contains("data-mode=\"web\""), "the web page");
        assert!(!body.contains(&f.key), "the key is never written into the page");
        let wrong = ("Cookie", format!("du_k_{}=ffffffffffffffffffffffffffffffff", f.port));
        assert_eq!(f.get("/", &[wrong]).0, 403, "wrong cookie");
        assert!(!body.contains(&f.session), "the session is never written into the page");
    }

    #[test]
    fn repeated_headers_and_absolute_uris() {
        let f = start("dup");
        let c = f.cookie();
        let evil_host = ("Host", "evil.example".to_string());
        assert_eq!(f.get("/", &[c.clone(), evil_host]).0, 400, "two Hosts");
        let mut two_origins = f.good();
        two_origins.push(("Origin", "http://evil.example".into()));
        assert_eq!(f.act(&two_origins, "terminal").0, 400, "two Origins");
        let mut two_xdu = f.good();
        two_xdu.push(("X-DU", "1".into()));
        assert_eq!(f.act(&two_xdu, "terminal").0, 400, "two X-DU");
        // an absolute-form target names another authority: the Host header still rules
        let target = format!("http://evil.example:{}/", f.port);
        let (st, _, _) = http(f.port, "GET", &target, &[("Host", "evil.example".into()), c.clone()], "");
        assert_eq!(st, 421);
        assert_eq!(http(f.port, "GET", "/", &[f.host(), c, ("Origin", "null".into())], "").0, 403, "Origin: null");
        // a refused body is answered with a fixed message that echoes nothing
        let (st, head, body) = http(f.port, "POST", "/act", &f.good(), r#"{"act":"<b>x</b>"}"#);
        assert_eq!((st, body.as_str()), (400, "bad message"));
        assert!(head.contains("content-security-policy") && head.contains("nosniff"));
        assert!(f.rec.opens.lock().unwrap().is_empty());
    }

    #[test]
    fn host_and_origin_are_checked() {
        let f = start("host");
        let c = f.cookie();
        for host in [format!("evil.example:{}", f.port), format!("127.0.0.1:{}", f.port + 1), "127.0.0.1".into(), format!("localhost.evil.example:{}", f.port)] {
            let (st, _, _) = http(f.port, "GET", "/", &[("Host", host.clone()), c.clone()], "");
            assert_eq!(st, 421, "rebinding-style host {host}");
        }
        assert_eq!(http(f.port, "GET", "/", &[("Host", format!("localhost:{}", f.port)), c.clone()], "").0, 200);
        let evil = ("Origin", "http://evil.example".to_string());
        assert_eq!(f.get("/", &[c, evil]).0, 403, "cross-origin read");
    }

    #[test]
    fn actions_need_cookie_header_and_origin() {
        let f = start("act");
        let good = f.good();
        let without = |name: &str| good.iter().filter(|(k, _)| *k != name).cloned().collect::<Vec<_>>();
        assert_eq!(f.act(&without("X-DU"), "terminal").0, 403, "no X-DU");
        assert_eq!(f.act(&without("Origin"), "terminal").0, 403, "no Origin");
        assert_eq!(f.act(&without("Cookie"), "terminal").0, 403, "no cookie");
        let mut evil = without("Origin");
        evil.push(("Origin", "http://evil.example".into()));
        assert_eq!(f.act(&evil, "terminal").0, 403, "wrong Origin");
        assert_eq!(http(f.port, "GET", "/act", &[f.host(), f.cookie()], "").0, 405);
        assert!(f.rec.opens.lock().unwrap().is_empty(), "nothing ran");

        // accepted: the recorder sees exactly the planned `open` arguments
        let (st, _, body) = f.act(&good, "terminal");
        assert_eq!((st, body.as_str()), (200, "Done"));
        let (st, _, _) = f.act(&good, "finder");
        assert_eq!(st, 200);
        let big: OsString = f.home.join("big").into();
        assert_eq!(
            *f.rec.opens.lock().unwrap(),
            vec![vec!["-b".into(), TERMINAL.into(), big.clone()], vec!["-R".into(), big]]
        );
        let (st, _, body) = f.act(&good, "copy_cd");
        assert_eq!((st, body.as_str()), (200, "Copied"));
        assert_eq!(f.rec.copies.lock().unwrap()[0], format!("cd '{}'", f.home.join("big").display()).into_bytes());

        // app-only commands are refused in the web view
        for a in ["measure", "measure_deeper", "open_fda", "reveal_snapshots", "cancel"] {
            assert_eq!(f.act(&good, a).0, 400, "{a}");
        }
        // stale snapshot, path instead of id, oversized and malformed bodies
        let stale = r#"{"act":"terminal","id":"n1","snap":"old"}"#;
        assert_eq!(http(f.port, "POST", "/act", &good, stale).0, 409);
        let path = format!(r#"{{"act":"terminal","id":"/etc","snap":"{}"}}"#, f.gen);
        assert_eq!(http(f.port, "POST", "/act", &good, &path).0, 400);
        let big_body = format!(r#"{{"act":"csp_violation","detail":"{}"}}"#, "x".repeat(5000));
        let (st, head, _) = http(f.port, "POST", "/act", &good, &big_body);
        assert_eq!(st, 413);
        assert!(head.contains("content-security-policy") && head.contains("nosniff"), "413 carries the headers");
        assert_eq!(http(f.port, "POST", "/act", &good, "{\"act\":\"terminal\",\"path\":\"/\"}").0, 400);
        assert_eq!(f.rec.opens.lock().unwrap().len(), 2, "no refused action ran");
    }

    #[test]
    fn views_and_stale_snapshots() {
        let f = start("view");
        let (st, _, body) = f.get(&format!("/view/{}?snap={}", f.dir_id, f.gen), &[f.cookie()]);
        assert_eq!(st, 200);
        assert!(body.contains("hx-swap-oob"), "a view fragment");
        assert_eq!(f.get(&format!("/view/{}?snap=old", f.dir_id), &[f.cookie()]).0, 409);
        assert_eq!(f.get("/view/../../etc/passwd?snap=x", &[f.cookie()]).0, 409);
    }
}
