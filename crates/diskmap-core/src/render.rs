//! HTML with maud. Every value from the disk goes through maud's escaping;
//! no inline script, style or event-handler attribute is ever written.

use std::fmt::Write;

use maud::{html, Markup, DOCTYPE};

use crate::layout::Rect;
use crate::model::{Model, BOX};
use crate::walk::NodeKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    App,
    Web,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::App => "app",
            Mode::Web => "web",
        }
    }
}

/// Bytes in decimal units, as Finder shows them.
pub fn fmt_bytes(b: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// `YYYY-MM-DD HH:MM ZONE` in this Mac's local time zone, from Unix seconds.
/// The offset and zone name come from `localtime_r`, so daylight saving is
/// applied for the date shown, not for today. Falls back to UTC on failure.
pub fn fmt_time(t: i64) -> String {
    match local_offset(t) {
        Some((off, zone)) => fmt_time_at(t, off, &zone),
        None => fmt_time_at(t, 0, "UTC"),
    }
}

/// The local UTC offset in seconds and the zone abbreviation at time `t`.
fn local_offset(t: i64) -> Option<(i64, String)> {
    let tt: libc::time_t = t.try_into().ok()?;
    // SAFETY: tzset only (re)reads TZ and the system zone; localtime_r need
    // not do so. `tm` is plain data; localtime_r writes it, null on error.
    extern "C" {
        fn tzset();
    }
    unsafe { tzset() };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&tt, &mut tm) }.is_null() {
        return None;
    }
    let zone = if tm.tm_zone.is_null() {
        String::new()
    } else {
        // SAFETY: tm_zone points to a static NUL-terminated zone name.
        unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) }.to_string_lossy().into_owned()
    };
    let off = tm.tm_gmtoff as i64;
    let zone = if zone.is_empty() || !zone.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-') {
        let (sign, a) = if off < 0 { ('-', -off) } else { ('+', off) };
        format!("UTC{sign}{:02}:{:02}", a / 3600, a % 3600 / 60)
    } else {
        zone
    };
    Some((off, zone))
}

/// `YYYY-MM-DD HH:MM ZONE` for Unix seconds `t` shifted by `offset` seconds
/// (civil-from-days, no time crate).
pub fn fmt_time_at(t: i64, offset: i64, zone: &str) -> String {
    let t = t + offset;
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} {zone}", secs / 3600, secs % 3600 / 60)
}

fn age(now: i64, t: i64) -> String {
    if t <= 0 {
        return "".into();
    }
    let d = (now - t).max(0) / 86400;
    match d {
        0 => "today".into(),
        1..=60 => format!("{d} days"),
        61..=729 => format!("{} months", d / 30),
        _ => format!("{} years", d / 365),
    }
}

fn acts(m: &Model, id: usize) -> Option<&'static str> {
    let t = m.nodes[id].target.as_ref()?;
    Some(if m.can_deepen(id) {
        "terminal finder copy_path copy_cd measure_deeper"
    } else if t.is_dir {
        "terminal finder copy_path copy_cd"
    } else {
        "terminal finder copy_path"
    })
}

fn deeper_note(m: &Model, id: usize) -> Option<String> {
    let d = m.nodes[id].deeper?;
    Some(format!("measured deeper {}, down to {}", fmt_time(d.at), fmt_bytes(d.min_node)))
}

fn tile(m: &Model, id: usize, nested: bool) -> Markup {
    let n = &m.nodes[id];
    let mut cls = format!("n g{}", n.group);
    let _ = write!(cls, " {}{id}", if nested { "q" } else { "p" });
    if nested {
        cls.push_str(" inner");
    }
    if n.kind == NodeKind::Rest {
        cls.push_str(" rest");
    }
    if n.rule.is_some() || n.cand * 2 >= n.size.max(1) {
        cls.push_str(" cand");
    }
    let end = m.view_of(id);
    let zoom = if m.nodes[end].zoomable() { Some(format!("n{end}")) } else { None };
    let get = zoom.as_ref().map(|z| view_url(m, z));
    let label = m.label(id);
    let mut tip = format!("{label} \u{2014} {}", fmt_bytes(n.size));
    if let Some(r) = n.rule {
        let _ = write!(tip, " \u{2014} {}", r.label());
    } else if n.cand > 0 {
        let _ = write!(tip, " \u{2014} {} removable", fmt_bytes(n.cand));
    }
    if let Some(d) = deeper_note(m, end) {
        let _ = write!(tip, " \u{2014} {d}");
    }
    let kids: Vec<usize> = if nested {
        vec![]
    } else {
        m.nodes[end].children.iter().copied().filter(|c| m.nested.get(c).is_some_and(|(h, _)| *h == id)).collect()
    };
    html! {
        div class=(cls) data-id=(format!("n{end}")) data-zoom=[zoom] data-acts=[acts(m, end)] data-tip=(tip)
            hx-get=[get.as_ref()] hx-target=[get.as_ref().map(|_| "#map")] hx-swap=[get.as_ref().map(|_| "innerHTML")]
            hx-trigger=[get.as_ref().map(|_| "click consume")] {
            div.lbl { span.nm { (label) } small { (fmt_bytes(n.size)) } }
            @for k in kids { (tile(m, k, true)) }
        }
    }
}

fn crumbs(m: &Model, view: usize) -> Markup {
    let chain = m.chain(view);
    let up = m.up(view).map(|p| format!("n{p}"));
    let here = acts(m, view);
    html! {
        // Up does what Esc does; ui.js presses it on Esc.
        @if let Some(u) = &up {
            button.up id="up" type="button" title="Up one level (Esc)" data-zoom=(u)
                hx-get=(view_url(m, u)) hx-target="#map" hx-swap="innerHTML" hx-trigger="click consume" { "\u{2191} Up" }
        } @else {
            button.up id="up" type="button" title="Already at the top" disabled { "\u{2191} Up" }
        }
        @for (i, &c) in chain.iter().enumerate() {
            @if i > 0 { span.sep { "\u{203a}" } }
            @if i + 1 == chain.len() {
                span.here data-id=(format!("n{c}")) data-acts=[acts(m, c)] {
                    (m.nodes[c].name) " " small { (fmt_bytes(m.nodes[c].size)) }
                    @if let Some(d) = deeper_note(m, c) { " " small.deeper { "(" (d) ")" } }
                }
            } @else {
                // every segment of a collapsed chain keeps its own id for actions;
                // clicking one inside the current chain stays on this view
                @let z = format!("n{}", m.view_of(c));
                button.crumb type="button" data-zoom=(z) data-id=(format!("n{c}")) data-acts=[acts(m, c)]
                    hx-get=(view_url(m, &z)) hx-target="#map" hx-swap="innerHTML" hx-trigger="click consume" { (m.nodes[c].name) }
            }
        }
        // The same menu as right-click, for the folder on screen.
        @if let Some(a) = here {
            button.acts type="button" title="Actions for this folder" data-menu="1" data-id=(format!("n{view}")) data-acts=(a) { "Actions \u{25be}" }
        }
    }
}

/// The tiles of one view, wrapped so `ui.js` knows where Esc goes.
pub fn view_tiles(m: &Model, view: usize) -> Markup {
    let up = m.up(view).map(|p| format!("n{p}"));
    html! {
        div.view data-view=(format!("n{view}")) data-up=[up] {
            @for &k in &m.nodes[view].children { @if m.tile.contains_key(&k) { (tile(m, k, false)) } }
        }
    }
}

/// The URL htmx fetches for a view, tied to this snapshot's generation.
pub fn view_url(m: &Model, id: &str) -> String {
    format!("/view/{id}?snap={}", m.generation())
}

/// `GET /view/{id}`: the tiles (swapped into `#map` by htmx) and the
/// breadcrumb (swapped out of band). Every hx-* attribute sits on the element
/// it acts on; nothing is inherited.
pub fn view_fragment(m: &Model, view: usize) -> Markup {
    html! {
        (view_tiles(m, view))
        nav id="crumbs" aria-label="Location" hx-swap-oob="true" { (crumbs(m, view)) }
    }
}

/// htmx 4 settings, read from a meta tag (no inline script): no history cache,
/// no injected indicator styles, same-origin requests only, and error
/// responses never swapped in (`ui.js` handles 409).
pub const HTMX_CONFIG: &str =
    r#"{"history":false,"includeIndicatorCSS":false,"mode":"same-origin","noSwap":[204,304,"4xx","5xx"]}"#;

fn pct(r: &Rect, outer: &Rect) -> String {
    let p = r.percent_of(outer);
    format!("left:{:.4}%;top:{:.4}%;width:{:.4}%;height:{:.4}%", p.x, p.y, p.w, p.h)
}

/// Per-snapshot stylesheet: one class per tile position, so no inline styles.
pub fn view_css(m: &Model) -> String {
    let mut s = String::with_capacity(64 * (m.tile.len() + m.nested.len()));
    let mut ids: Vec<_> = m.tile.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let _ = writeln!(s, ".p{id}{{{}}}", pct(&m.tile[&id], &BOX));
    }
    let mut ids: Vec<_> = m.nested.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let (host, r) = m.nested[&id];
        let t = m.tile[&host];
        let _ = writeln!(s, ".q{id}{{{}}}", pct(&r, &Rect::new(0.0, 0.0, t.w, t.h)));
    }
    s
}

fn controls(mode: Mode) -> Markup {
    html! {
        @if mode == Mode::App {
            div.controls {
                button id="measure" type="button" data-cmd="measure" { "Measure again" }
                button id="cancel" type="button" data-cmd="cancel" hidden { "Cancel" }
                button type="button" data-cmd="reveal_snapshots" { "Snapshots folder" }
                span id="progress" {}
            }
        }
    }
}

fn head(title: &str, gen: Option<&str>) -> Markup {
    html! {
        head {
            meta charset="utf-8";
            meta name="viewport" content="width=device-width, initial-scale=1";
            title { (title) }
            meta name="htmx-config" content=(HTMX_CONFIG);
            link rel="stylesheet" href="/assets/page.css";
            @if let Some(g) = gen { link rel="stylesheet" href=(format!("/assets/view-{g}.css")); }
            script src="/assets/htmx.min.js" defer {}
            script src="/assets/ui.js" defer {}
        }
    }
}

fn chrome() -> Markup {
    html! {
        div id="tip" hidden {}
        div id="menu" hidden role="menu" {}
        div id="toast" hidden role="status" {}
    }
}

/// The page when there is no snapshot yet.
pub fn empty_page(mode: Mode) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            (head("Disk Map", None))
            body data-mode=(mode.as_str()) data-snap="" {
                header { h1 { "Disk Map" } p.meta { "No measurement yet." } (controls(mode)) }
                main.empty {
                    p { "Disk Map measures your home folder, /Applications and Homebrew, and shows where the space goes." }
                    p { "It never deletes anything." }
                }
                (chrome())
            }
        }
    }
}

/// The full page for a model, opened at `view` (a node with a view).
pub fn page(m: &Model, mode: Mode, view: usize) -> Markup {
    let s = &m.snap;
    let used = s.volume.total.saturating_sub(s.volume.free);
    let now = s.measured_at;
    let problems = s.unreadable.len();
    html! {
        (DOCTYPE)
        html lang="en" {
            (head("Disk Map", Some(m.generation())))
            body data-mode=(mode.as_str()) data-snap=(m.generation()) {
                header {
                    h1 { "Disk Map" }
                    p.meta {
                        "Measured " (fmt_time(s.measured_at)) " \u{b7} " (s.timing.dirs) " folders, " (s.timing.files) " files in "
                        (format!("{:.1}", s.timing.wall_ms as f64 / 1000.0)) " s"
                    }
                    div.stats {
                        span { b { (fmt_bytes(used)) } " used of " (fmt_bytes(s.volume.total)) }
                        span { b { (fmt_bytes(s.volume.free)) } " free" }
                        span { b { (fmt_bytes(m.candidate_total())) } " in cleanup candidates" }
                    }
                    (controls(mode))
                }
                nav id="crumbs" aria-label="Location" { (crumbs(m, view)) }
                div id="map" { (view_tiles(m, view)) }
                p.hint {
                    "Click a tile to zoom in, Esc to go up, right-click for actions. Striped tiles are mostly cleanup candidates. Items under "
                    (fmt_bytes(s.options.min_node)) " are grouped as \u{201c}(smaller items)\u{201d}"
                    @if mode == Mode::App { "; right-click a folder and choose Measure deeper here to see them" }
                    "."
                }
                @if s.other_clamped {
                    p.note { "The measured folders add up to more than the used space (APFS clones or shared blocks), so \u{201c}macOS and other volumes\u{201d} is shown as zero." }
                }
                @if problems > 0 || !s.skipped_mounts.is_empty() || !s.options.skipped_by_rule.is_empty() {
                    section.problems {
                        h2 { "Not measured" }
                        @if problems > 0 {
                            p { (problems) " places could not be read. If many are under ~/Library, give Disk Map Full Disk Access in System Settings \u{203a} Privacy & Security." }
                            @if mode == Mode::App { button type="button" data-cmd="open_fda" { "Open Full Disk Access settings" } }
                            details { summary { "Show the list" }
                                ul { @for p in s.unreadable.iter().take(500) { li { code { (m.display_path(std::path::Path::new(&p.path))) } @if let Some(w) = &p.what { " (" (w) ")" } } } }
                            }
                        }
                        @for p in &s.options.skipped_by_rule { p { "Skipped on purpose: " code { (m.display_path(std::path::Path::new(&p.path))) } " (cloud files are not local)." } }
                        @for p in &s.skipped_mounts { p { "Another volume, not entered: " code { (m.display_path(std::path::Path::new(&p.path))) } } }
                    }
                }
                section {
                    h2 { "Cleanup candidates " small { (s.candidates.len()) " places, " (fmt_bytes(m.candidate_total())) } }
                    p.hint { "Usually safe to remove or rebuild. Disk Map deletes nothing: right-click to open a terminal or Finder there." }
                    table id="cands" {
                        thead { tr { th { "Place" } th { "Why" } th.num { "Size" } th.num { "Last change" } } }
                        tbody {
                            @for (i, c) in s.candidates.iter().enumerate() {
                                tr data-id=(format!("c{i}")) data-acts=(if c.is_dir { "terminal finder copy_path copy_cd" } else { "terminal finder copy_path" })
                                   data-tip=(format!("{} \u{2014} {}", c.path, fmt_bytes(c.size))) {
                                    td { code { (m.display_path(&c.path_buf())) } }
                                    td { (c.kind.label()) }
                                    td.num { (fmt_bytes(c.size)) }
                                    td.num { (age(now, c.mtime)) }
                                }
                            }
                        }
                    }
                }
                (chrome())
            }
        }
    }
}
