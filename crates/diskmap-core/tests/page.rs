//! Model, rendering, handler and action checks on a small hand-made snapshot,
//! including hostile file names.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use diskmap_core::actions::{self, Act, Msg, Plan};
use diskmap_core::handler::{handle, Req, CSP};
use diskmap_core::model::{Id, Model, ROOT};
use diskmap_core::render::Mode;
use diskmap_core::rules::Rule;
use diskmap_core::snapshot::*;
use diskmap_core::walk::NodeKind;

const HOSTILE: [&str; 4] = ["<script>alert(1)</script>", "\"><svg onload=alert(1)>", "it's \"quoted\" & <b>", "line\nbreak"];
const G: u64 = 1 << 30;

fn node(name: &str, size: u64, kind: NodeKind, children: Vec<SNode>) -> SNode {
    SNode { name: name.into(), name_b64: None, size, cand: 0, mtime: 0, kind: None, node: kind, children, deeper: None }
}

/// home (10 G) = hostile[0] dir (4 G: 2 G file + 2 G rest) + hostile[1..] files + rest.
fn snapshot(home: &Path) -> Snapshot {
    let inner = node("big.bin", 2 * G, NodeKind::File, vec![]);
    let d = node(HOSTILE[0], 4 * G, NodeKind::Dir, vec![inner, node("(smaller items)", 2 * G, NodeKind::Rest, vec![])]);
    let mut kids = vec![d];
    for h in &HOSTILE[1..] {
        kids.push(node(h, G, NodeKind::File, vec![]));
    }
    kids.push(node("(smaller items)", 3 * G, NodeKind::Rest, vec![]));
    let mut root = node("~ (home)", 10 * G, NodeKind::Dir, kids);
    root.cand = G;
    Snapshot {
        schema_version: SCHEMA_VERSION,
        measured_at: 1_797_000_000,
        generation: "00112233deadbeef".into(),
        options: SOptions { max_depth: Some(4), min_node: G, min_candidate: 100 << 20, one_device: true, skipped_by_rule: vec![] },
        volume: Volume { total: 100 * G, free: 50 * G },
        home_dir: home.to_string_lossy().into_owned(),
        home_dir_b64: None,
        home: root,
        applications: 5 * G,
        homebrew: 0,
        other_clamped: false,
        candidates: vec![SCand { path: home.join(HOSTILE[1]).to_string_lossy().into_owned(), path_b64: None, size: G, kind: Rule::Cache, mtime: 0, is_dir: false }],
        unreadable: vec![SPath { path: home.join(HOSTILE[3]).to_string_lossy().into_owned(), path_b64: None, errno: Some(1), what: Some("read_dir".into()) }],
        skipped_mounts: vec![],
        timing: Timing::default(),
    }
}

struct Home(PathBuf);
impl Home {
    /// A real folder holding the hostile names, so actions can check existence.
    fn new(tag: &str) -> Home {
        let p = std::env::temp_dir().join(format!("diskmap-page-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join(HOSTILE[0])).unwrap();
        fs::write(p.join(HOSTILE[0]).join("big.bin"), b"x").unwrap();
        for h in &HOSTILE[1..] {
            fs::write(p.join(h), b"x").unwrap();
        }
        Home(p.canonicalize().unwrap())
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn get(m: Option<&Model>, path: &str, query: &str) -> diskmap_core::handler::Resp {
    handle(m, Mode::App, &Req { method: "GET", path, query })
}

fn all_html(m: &Model) -> Vec<String> {
    let mut v = vec![String::from_utf8(get(Some(m), "/", "").body).unwrap()];
    for (i, n) in m.nodes.iter().enumerate() {
        if n.zoomable() {
            let r = get(Some(m), &format!("/view/n{i}"), &format!("snap={}", m.generation()));
            assert_eq!(r.status, 200, "view n{i}");
            v.push(String::from_utf8(r.body).unwrap());
        }
    }
    v
}

/// Every real tag and its attribute names, read like a browser would
/// (quoted values skipped). Text that maud escaped never starts a tag.
fn tags(html: &str) -> Vec<(String, Vec<String>)> {
    let b = html.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while let Some(k) = html[i..].find('<') {
        i += k + 1;
        if b.get(i).is_some_and(|c| *c == b'/' || *c == b'!') {
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let tag = html[start..i].to_ascii_lowercase();
        let mut attrs = vec![];
        loop {
            while i < b.len() && (b[i] == b' ' || b[i] == b'\n') {
                i += 1;
            }
            if i >= b.len() || b[i] == b'>' || b[i] == b'/' {
                break;
            }
            let s = i;
            while i < b.len() && !b" =>".contains(&b[i]) {
                i += 1;
            }
            attrs.push(html[s..i].to_ascii_lowercase());
            if i < b.len() && b[i] == b'=' {
                i += 1;
                let q = b[i];
                assert_eq!(q, b'"', "maud always quotes attribute values");
                i += 1 + html[i + 1..].find('"').unwrap() + 1;
            }
        }
        out.push((tag, attrs));
    }
    out
}

#[test]
fn hostile_names_are_escaped_everywhere() {
    let h = Home::new("esc");
    let m = Model::new(snapshot(&h.0));
    for html in all_html(&m) {
        assert_eq!(html.matches("<script").count(), if html.starts_with("<!DOCTYPE") { 2 } else { 0 }, "only htmx.min.js and ui.js");
        assert!(!html.contains("<svg"), "no injected element");
        assert!(!html.contains("& <b>"), "no injected element (the page's own <b> is fine)");
        for (tag, attrs) in tags(&html) {
            for a in &attrs {
                assert!(!a.starts_with("on"), "event-handler attribute {a} on <{tag}>");
                assert!(a != "style" && !a.starts_with("hx-on"), "{a} on <{tag}>");
            }
            assert!(!["svg", "b", "img", "iframe"].contains(&tag.as_str()) || tag == "b" && attrs.is_empty(), "<{tag}>");
        }
    }
    let page = String::from_utf8(get(Some(&m), "/", "").body).unwrap();
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}

#[test]
fn every_response_has_the_security_headers() {
    let h = Home::new("hdr");
    let m = Model::new(snapshot(&h.0));
    let g = format!("snap={}", m.generation());
    let css = format!("/assets/view-{}.css", m.generation());
    for (path, q, status) in [
        ("/", "", 200),
        ("/assets/page.css", "", 200),
        ("/assets/ui.js", "", 200),
        ("/assets/htmx.min.js", "", 200),
        ("/assets/htmx.VERSION", "", 404),
        ("/assets/htmx.LICENSE", "", 404),
        (css.as_str(), "", 200),
        ("/assets/view-0000.css", "", 404),
        ("/view/n0", g.as_str(), 200),
        ("/view/n0", "snap=old", 409),
        ("/view/n0", "", 409),
        ("/view/n999999", g.as_str(), 404),
        ("/view/n01", g.as_str(), 404),
        ("/view/../etc/passwd", g.as_str(), 404),
        ("/assets/../Cargo.toml", "", 404),
        ("/nope", "", 404),
    ] {
        let r = get(Some(&m), path, q);
        assert_eq!(r.status, status, "{path}?{q}");
        let hv = |k: &str| r.headers.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(hv("Content-Security-Policy"), Some(CSP), "{path}");
        assert_eq!(hv("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(hv("Cache-Control"), Some("no-store"));
    }
    assert_eq!(handle(Some(&m), Mode::App, &Req { method: "POST", path: "/", query: "" }).status, 405);
    assert_eq!(get(None, "/", "").status, 200, "empty state page");
    assert_eq!(get(None, "/view/n0", "snap=x").status, 409);
}

/// Every view's breadcrumb has a visible Up button (Esc presses it) that goes
/// where `Model::up` says, disabled at the top, and an Actions button for the
/// folder on screen whenever that folder has actions.
#[test]
fn breadcrumb_has_up_and_actions_buttons() {
    let h = Home::new("up");
    let m = Model::new(snapshot(&h.0));
    let q = format!("snap={}", m.generation());
    let mut checked = 0;
    for v in (0..m.nodes.len()).filter(|&i| m.nodes[i].zoomable() && m.view_of(i) == i) {
        let frag = String::from_utf8(get(Some(&m), &format!("/view/n{v}"), &q).body).unwrap();
        let crumbs = &frag[frag.find("id=\"crumbs\"").expect("breadcrumb in every view")..];
        let up_tag = &crumbs[crumbs.find("id=\"up\"").expect("an Up button in every breadcrumb")..];
        let up_tag = &up_tag[..up_tag.find('>').unwrap()];
        match m.up(v) {
            Some(p) => assert!(up_tag.contains(&format!("hx-get=\"/view/n{p}?{q}\"")), "view n{v}: {up_tag}"),
            None => assert!(up_tag.contains("disabled") && !up_tag.contains("hx-get"), "top view: {up_tag}"),
        }
        let has_menu = crumbs.contains("data-menu=\"1\"");
        let acts_here = m.nodes[v].target.is_some();
        assert_eq!(has_menu, acts_here, "view n{v}: Actions button only where actions exist");
        if has_menu {
            let b = &crumbs[crumbs.find("data-menu=\"1\"").unwrap()..];
            assert!(b[..b.find('>').unwrap()].contains(&format!("data-id=\"n{v}\"")), "menu acts on the folder shown");
        }
        checked += 1;
    }
    assert!(checked >= 2, "top and at least one folder view");
}

/// htmx is used narrowly: every element that fetches a view carries its own
/// hx-get, hx-target and hx-swap (nothing inherited), fetches only a
/// `/view/` URL of the current snapshot, and no attribute that runs code,
/// boosts links or pushes history appears anywhere.
#[test]
fn htmx_attributes_are_explicit_and_narrow() {
    let h = Home::new("hx");
    let m = Model::new(snapshot(&h.0));
    let page = String::from_utf8(get(Some(&m), "/", "").body).unwrap();
    assert!(page.contains("name=\"htmx-config\""), "config comes from a meta tag");
    let cfg = diskmap_core::render::HTMX_CONFIG;
    for k in ["\"history\":false", "\"includeIndicatorCSS\":false", "\"mode\":\"same-origin\"", "\"4xx\""] {
        assert!(cfg.contains(k), "htmx config lacks {k}");
    }
    let allowed = ["hx-get", "hx-target", "hx-swap", "hx-trigger", "hx-swap-oob"];
    let mut gets = 0;
    for html in all_html(&m) {
        for (tag, attrs) in tags(&html) {
            let hx: Vec<&String> = attrs.iter().filter(|a| a.starts_with("hx-")).collect();
            for a in &hx {
                assert!(allowed.contains(&a.as_str()), "{a} on <{tag}>");
            }
            let has = |k: &str| attrs.iter().any(|a| a == k);
            if has("hx-get") {
                gets += 1;
                assert!(has("hx-target") && has("hx-swap") && has("hx-trigger") && has("data-zoom"), "<{tag}> {attrs:?}");
            }
            assert_eq!(has("data-zoom"), has("hx-get"), "every zoomable element fetches, and only those");
        }
        // hx-get values: only this snapshot's view URLs, for ids with a view
        for part in html.split("hx-get=\"").skip(1) {
            let url = &part[..part.find('"').unwrap()];
            let (path, q) = url.split_once("?").unwrap();
            assert_eq!(q, format!("snap={}", m.generation()));
            let id = path.strip_prefix("/view/").unwrap();
            assert!(matches!(m.parse_id(id), Some(Id::Node(k)) if m.nodes[k].zoomable()), "{url}");
        }
        for (needle, value) in [("hx-target=\"", "#map"), ("hx-swap=\"", "innerHTML"), ("hx-trigger=\"", "click consume")] {
            for part in html.split(needle).skip(1) {
                assert_eq!(&part[..part.find('"').unwrap()], value);
            }
        }
    }
    assert!(gets > 0, "some tiles zoom");
    // a view fragment carries the breadcrumb out of band, and nothing else does
    let frag = String::from_utf8(get(Some(&m), "/view/n0", &format!("snap={}", m.generation())).body).unwrap();
    assert_eq!(frag.matches("hx-swap-oob=\"true\"").count(), 1);
    assert!(frag.contains("<nav id=\"crumbs\""));
    assert!(!page.contains("hx-swap-oob"));
}

#[test]
fn views_cover_the_tree_and_links_resolve() {
    let h = Home::new("views");
    let m = Model::new(snapshot(&h.0));
    // root: home's 5 children + Applications + macOS and other
    let root = &m.nodes[ROOT];
    assert_eq!(root.children.len(), 7);
    assert_eq!(root.size, root.children.iter().map(|&c| m.nodes[c].size).sum::<u64>());
    let other = root.children.iter().find(|&&c| m.nodes[c].name == "macOS and other volumes").unwrap();
    assert_eq!(m.nodes[*other].size, 50 * G - 10 * G - 5 * G);
    assert!(m.nodes[*other].target.is_none(), "synthetic nodes have no actions");
    for (i, n) in m.nodes.iter().enumerate() {
        for c in &n.children {
            assert!(m.tile.contains_key(c) || m.next[i].is_some(), "child {c} of {i} has a tile");
        }
    }
    for html in all_html(&m) {
        for part in html.split("data-zoom=\"").skip(1) {
            let id = &part[..part.find('"').unwrap()];
            assert!(matches!(m.parse_id(id), Some(Id::Node(k)) if m.nodes[k].zoomable()), "{id}");
        }
    }
    let css = String::from_utf8(get(Some(&m), &format!("/assets/view-{}.css", m.generation()), "").body).unwrap();
    assert!(css.lines().all(|l| l.starts_with(".p") || l.starts_with(".q")));
}

/// home = chain a/b/c/d/e/f/g/h (each holding one subfolder and a tiny rest;
/// h holds two 2 G files) + wide (one 2 G subfolder and a 2 G rest).
fn chain_snapshot(home: &Path) -> Snapshot {
    let small = |s: u64| node("(smaller items)", s, NodeKind::Rest, vec![]);
    let mut n = node("h", 4 * G, NodeKind::Dir, vec![node("x.bin", 2 * G, NodeKind::File, vec![]), node("y.bin", 2 * G, NodeKind::File, vec![])]);
    for name in ["g", "f", "e", "d", "c", "b", "a"] {
        let s = n.size + 1000;
        n = node(name, s, NodeKind::Dir, vec![n, small(1000)]);
    }
    let a_size = n.size;
    let wide = node("wide", 4 * G, NodeKind::Dir, vec![node("sub", 2 * G, NodeKind::Dir, vec![]), small(2 * G)]);
    let mut s = snapshot(home);
    s.home = node("~ (home)", a_size + 4 * G, NodeKind::Dir, vec![n, wide]);
    s.candidates.clear();
    s.unreadable.clear();
    s
}

#[test]
fn single_child_chains_collapse_into_one_tile() {
    let h = Home::new("chain");
    let m = Model::new(chain_snapshot(&h.0));
    let id = |name: &str| m.nodes.iter().position(|n| n.name == name).unwrap();
    let (a, hh, wide) = (id("a"), id("h"), id("wide"));
    assert_eq!(m.view_of(a), hh, "the chain a..h is one view");
    assert_eq!(m.label(a), "a/b/c/d/e/f/g/h");
    assert_eq!(m.view_of(wide), wide, "a 2 G rest is not under the 1 G cut: no merge");
    assert_eq!(m.up(hh), Some(ROOT), "Esc from h goes back past the chain");

    // the root view shows one tile for the chain, zooming to h
    let g = format!("snap={}", m.generation());
    let page = String::from_utf8(get(Some(&m), "/", "").body).unwrap();
    assert!(page.contains(&format!("data-zoom=\"n{hh}\"")), "tile zooms straight to h");
    assert!(page.contains(">a/b/c/d/e/f/g/h<"));
    // every middle segment's view request lands on h's view
    let hv = String::from_utf8(get(Some(&m), &format!("/view/n{hh}"), &g).body).unwrap();
    for name in ["a", "b", "e", "g"] {
        let r = get(Some(&m), &format!("/view/n{}", id(name)), &g);
        assert_eq!(r.status, 200);
        assert_eq!(String::from_utf8(r.body).unwrap(), hv, "{name}");
    }
    // the breadcrumb lists every segment, each with its own id and real path
    for name in ["a", "b", "c", "d", "e", "f", "g"] {
        assert!(hv.contains(&format!("data-id=\"n{}\"", id(name))), "crumb {name}");
        let rel: String = ["a", "b", "c", "d", "e", "f", "g"].iter().take_while(|s| **s != name).chain([&name]).copied().collect::<Vec<_>>().join("/");
        assert_eq!(m.target(&format!("n{}", id(name))).unwrap().path, h.0.join(rel));
    }
    assert!(hv.contains(&format!("data-up=\"n{ROOT}\"")));
    // the views that are shown still add up and are laid out
    for v in [ROOT, hh, wide] {
        let n = &m.nodes[v];
        assert_eq!(n.size, n.children.iter().map(|&c| m.nodes[c].size).sum::<u64>());
        assert!(n.children.iter().all(|c| m.tile.contains_key(c)));
    }
    // nested previews in the chain tile are h's files, placed in a's tile
    for f in [id("x.bin"), id("y.bin")] {
        if let Some((host, _)) = m.nested.get(&f) {
            assert_eq!(*host, a);
        }
    }
}

fn msg(act: Act, id: &str, snap: &str) -> Msg {
    Msg { act, id: id.into(), snap: snap.into(), detail: String::new() }
}

fn id_of(m: &Model, name: &str) -> String {
    format!("n{}", m.nodes.iter().position(|n| n.name == name).unwrap())
}

#[test]
fn actions_are_checked() {
    let h = Home::new("act");
    let m = Model::new(snapshot(&h.0));
    let g = m.generation().to_owned();
    let t = "com.apple.Terminal";
    let dir = id_of(&m, HOSTILE[0]);
    let file = id_of(&m, HOSTILE[1]);

    assert_eq!(
        actions::plan(&m, &msg(Act::Terminal, &dir, &g), t),
        Ok(Plan::Open(vec!["-b".into(), t.into(), h.0.join(HOSTILE[0]).into()]))
    );
    assert_eq!(
        actions::plan(&m, &msg(Act::Terminal, &file, &g), t),
        Ok(Plan::Open(vec!["-b".into(), t.into(), h.0.clone().into()])),
        "a file opens its folder in the terminal, never the file"
    );
    assert_eq!(
        actions::plan(&m, &msg(Act::Finder, &file, &g), t),
        Ok(Plan::Open(vec!["-R".into(), h.0.join(HOSTILE[1]).into()]))
    );
    // copy cd: single-quoted, ' escaped
    let q = id_of(&m, HOSTILE[2]);
    let Ok(Plan::Copy(b)) = actions::plan(&m, &msg(Act::CopyCd, &q, &g), t) else { panic!() };
    let s = String::from_utf8(b).unwrap();
    assert_eq!(s, format!("cd '{}'", h.0.display()), "a file's cd goes to its folder");
    let Ok(Plan::Copy(b)) = actions::plan(&m, &msg(Act::CopyPath, &q, &g), t) else { panic!() };
    assert_eq!(b, h.0.join(HOSTILE[2]).as_os_str().as_bytes());
    assert_eq!(actions::sh_quote(Path::new("/a'b")), b"'/a'\\''b'");
    // a name with a newline (or ESC, CR, DEL) is never put on the clipboard
    let nl = id_of(&m, HOSTILE[3]);
    for act in [Act::CopyPath, Act::CopyCd] {
        let r = actions::plan(&m, &msg(act, &nl, &g), t);
        assert!(r.as_ref().is_err_and(|e| e.contains("control character")), "{act:?}: {r:?}");
    }
    assert!(actions::plan(&m, &msg(Act::Finder, &nl, &g), t).is_ok(), "other actions still work");
    for b in [&b"a\nb"[..], b"a\rb", b"a\x1bb", b"a\x7fb", b"\x01"] {
        assert!(actions::has_control(b), "{b:?}");
    }
    assert!(!actions::has_control("caf\u{e9} it's ~/x $(y)".as_bytes()));
    // a candidate id acts on the candidate's path
    assert!(actions::plan(&m, &msg(Act::Finder, "c0", &g), t).is_ok());

    // refused
    assert!(actions::plan(&m, &msg(Act::Terminal, &dir, "stale"), t).is_err(), "stale snapshot");
    assert!(actions::plan(&m, &msg(Act::Terminal, "n999", &g), t).is_err(), "unknown id");
    assert!(actions::plan(&m, &msg(Act::Terminal, "/etc", &g), t).is_err(), "a path is not an id");
    assert!(actions::plan(&m, &msg(Act::Terminal, &dir, &g), "com.evil.app").is_err(), "terminal not allowed");
    let other = id_of(&m, "macOS and other volumes");
    assert!(actions::plan(&m, &msg(Act::Finder, &other, &g), t).is_err(), "synthetic node");
    fs::remove_file(h.0.join(HOSTILE[1])).unwrap();
    assert!(actions::plan(&m, &msg(Act::Finder, &file, &g), t).is_err(), "gone since the measure");
}

#[test]
fn parent_folder_swapped_for_a_symlink_is_refused() {
    // security finding 2: big.bin's parent folder is replaced by a link to a
    // look-alike folder elsewhere; the last component alone still looks fine.
    let h = Home::new("swap");
    let m = Model::new(snapshot(&h.0));
    let g = m.generation().to_owned();
    let t = "com.apple.Terminal";
    let file = id_of(&m, "big.bin");
    let dir = id_of(&m, HOSTILE[0]);
    for act in [Act::Finder, Act::Terminal, Act::CopyPath, Act::CopyCd] {
        assert!(actions::plan(&m, &msg(act, &file, &g), t).is_ok(), "{act:?} before the swap");
    }
    let elsewhere = h.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("big.bin"), b"y").unwrap();
    fs::rename(h.0.join(HOSTILE[0]), h.0.join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, h.0.join(HOSTILE[0])).unwrap();
    for act in [Act::Finder, Act::Terminal, Act::CopyPath, Act::CopyCd] {
        let r = actions::plan(&m, &msg(act, &file, &g), t);
        assert!(r.as_ref().is_err_and(|e| e.contains("link")), "{act:?} after a parent swap: {r:?}");
        let r = actions::plan(&m, &msg(act, &dir, &g), t);
        assert!(r.is_err(), "{act:?} on the swapped folder itself: {r:?}");
    }
    assert_eq!(actions::still_real(&h.0), Ok(()), "the real home resolves to itself");
}

#[test]
fn folders_named_like_documents_are_not_given_to_a_terminal() {
    // security finding 3: a folder named x.command, x.app, x.terminal ... may be
    // treated as something to run by the terminal or LaunchServices.
    let h = Home::new("ext");
    let bad = ["x.command", "y.APP", "z.terminal", "w.tool", "v.sh", "u.Workflow"];
    let good = ["ok.git", ".cache", "com.apple.Safari", "plain", "trailing."];
    let mut kids = vec![];
    for n in bad.iter().chain(good.iter()) {
        fs::create_dir(h.0.join(n)).unwrap();
        fs::write(h.0.join(n).join("f.bin"), b"x").unwrap();
        kids.push(node(n, G, NodeKind::Dir, vec![node("f.bin", G, NodeKind::File, vec![])]));
    }
    let mut s = snapshot(&h.0);
    s.home.children = kids;
    s.home.size = (bad.len() + good.len()) as u64 * G;
    s.candidates.clear();
    s.unreadable.clear();
    let m = Model::new(s);
    let g = m.generation().to_owned();
    let t = "com.apple.Terminal";
    for n in bad {
        let id = id_of(&m, n);
        let r = actions::plan(&m, &msg(Act::Terminal, &id, &g), t);
        assert!(r.as_ref().is_err_and(|e| e.contains("Copy cd")), "{n}: {r:?}");
        // a file inside it would open the same folder: refused too
        let f = format!("n{}", m.nodes.iter().position(|x| x.name == "f.bin" && x.parent == m.parse_id(&id).and_then(|i| match i { Id::Node(i) => Some(i), _ => None })).unwrap());
        assert!(actions::plan(&m, &msg(Act::Terminal, &f, &g), t).is_err(), "{n}/f.bin");
        for act in [Act::Finder, Act::CopyCd, Act::CopyPath] {
            assert!(actions::plan(&m, &msg(act, &id, &g), t).is_ok(), "{n}: {act:?} still works");
        }
    }
    for n in good {
        let id = id_of(&m, n);
        assert_eq!(
            actions::plan(&m, &msg(Act::Terminal, &id, &g), t),
            Ok(Plan::Open(vec!["-b".into(), t.into(), h.0.join(n).into()])),
            "{n}"
        );
    }
}

#[test]
fn ipc_messages_are_parsed_strictly() {
    assert!(actions::parse(r#"{"act":"terminal","id":"n1","snap":"x"}"#).is_ok());
    assert!(actions::parse(r#"{"act":"terminal","id":"n1","snap":"x","path":"/etc"}"#).is_err(), "unknown field");
    assert!(actions::parse(r#"{"act":"rm","id":"n1"}"#).is_err(), "unknown action");
    assert!(actions::parse(&format!(r#"{{"act":"measure","detail":"{}"}}"#, "x".repeat(5000))).is_err(), "too long");
    assert!(actions::parse("not json").is_err());
}

#[test]
fn snapshot_save_load_round_trip() {
    let h = Home::new("save");
    let mut s = snapshot(&h.0);
    // a raw (non-UTF-8) name survives save and load, byte for byte
    s.home.children[1].name = "bad\u{fffd}name".into();
    s.home.children[1].name_b64 = Some(diskmap_core::b64::encode(b"bad\xffname"));
    let f = h.0.join("snap.json");
    s.save(&f).unwrap();
    let back = Snapshot::load(&f).unwrap();
    assert_eq!(back, s);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "snapshots are private");
    s.save(&f).unwrap();
    assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "also when replaced");
    assert_eq!(back.home.children[1].name_os().as_bytes(), b"bad\xffname");
    let m = Model::new(back);
    let id = m.nodes.iter().position(|n| n.name == "bad\u{fffd}name").unwrap();
    let t = m.target(&format!("n{id}")).unwrap();
    assert_eq!(t.path.as_os_str().as_bytes(), [h.0.as_os_str().as_bytes(), b"/bad\xffname"].concat());
}
