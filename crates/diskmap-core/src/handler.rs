//! The one request handler, shared by the app's `du://` scheme and the web server.
//! It owns routing, the security headers and the stale-snapshot check.

use crate::model::Model;
use crate::render::{self, Mode};

pub const PAGE_CSS: &str = include_str!("../assets/page.css");
pub const UI_JS: &str = include_str!("../assets/ui.js");
/// htmx 4.0.2, vendored; its sha256 is pinned in `assets/htmx.VERSION` and checked by a test.
pub const HTMX_JS: &[u8] = include_bytes!("../assets/htmx.min.js");
pub const HTMX_VERSION: &str = include_str!("../assets/htmx.VERSION");

pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Clone, Copy, Debug)]
pub struct Req<'a> {
    pub method: &'a str,
    /// Path only, without the query.
    pub path: &'a str,
    pub query: &'a str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

pub fn resp_with(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Resp {
    resp(status, ctype, body)
}

fn resp(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Resp {
    Resp {
        status,
        headers: vec![
            ("Content-Type", ctype.to_owned()),
            ("Content-Security-Policy", CSP.to_owned()),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("Cache-Control", "no-store".to_owned()),
            ("Referrer-Policy", "no-referrer".to_owned()),
        ],
        body: body.into(),
    }
}

const HTML: &str = "text/html; charset=utf-8";

pub fn text(status: u16, msg: &str) -> Resp {
    resp(status, "text/plain; charset=utf-8", msg.as_bytes())
}

/// The value of `key` in a query string; exact, no percent-decoding (our values never need it).
pub fn query_get<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

pub fn handle(model: Option<&Model>, mode: Mode, req: &Req) -> Resp {
    if req.method != "GET" {
        return text(405, "method not allowed");
    }
    match req.path {
        "/" | "/index.html" => match model {
            Some(m) => {
                // `?snap=<generation>&view=<id>` opens the page at a view; ignored if stale
                let view = match (query_get(req.query, "snap"), query_get(req.query, "view").and_then(|v| m.parse_id(v))) {
                    (Some(g), Some(crate::model::Id::Node(i))) if g == m.generation() && m.nodes[m.view_of(i)].zoomable() => {
                        m.view_of(i)
                    }
                    _ => crate::model::ROOT,
                };
                resp(200, HTML, render::page(m, mode, view).into_string())
            }
            None => resp(200, HTML, render::empty_page(mode).into_string()),
        },
        "/assets/page.css" => resp(200, "text/css; charset=utf-8", PAGE_CSS),
        "/assets/ui.js" => resp(200, "text/javascript; charset=utf-8", UI_JS),
        "/assets/htmx.min.js" => resp(200, "text/javascript; charset=utf-8", HTMX_JS),
        p => {
            if let Some(rest) = p.strip_prefix("/assets/view-").and_then(|r| r.strip_suffix(".css")) {
                return match model {
                    Some(m) if rest == m.generation() => resp(200, "text/css; charset=utf-8", render::view_css(m)),
                    _ => text(404, "not found"),
                };
            }
            if let Some(id) = p.strip_prefix("/view/") {
                let Some(m) = model else { return text(409, "no snapshot: reload") };
                if query_get(req.query, "snap") != Some(m.generation()) {
                    return text(409, "the snapshot changed: reload");
                }
                return match m.parse_id(id) {
                    Some(crate::model::Id::Node(i)) if m.nodes[m.view_of(i)].zoomable() => {
                        resp(200, HTML, render::view_fragment(m, m.view_of(i)).into_string())
                    }
                    _ => text(404, "not found"),
                };
            }
            text(404, "not found")
        }
    }
}
