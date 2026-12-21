//! The macOS app: one window, one webview on the `du://` scheme. The page is
//! served by the shared handler; actions arrive over IPC and are checked in Rust.

use std::borrow::Cow;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use diskmap_core::actions::{self, Act, Plan, OPEN};
use diskmap_core::handler::{handle, Req};
use diskmap_core::model::Model;
use diskmap_core::render::{fmt_bytes, Mode};
use diskmap_core::snapshot::{self, Snapshot};
use diskmap_core::walk::{Options, WalkError};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::http::{Request, Response};
use wry::{NewWindowResponse, WebViewBuilder};

use crate::{log, store};

const START: &str = "du://localhost/";
const FDA: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const TERMINAL: &str = "com.apple.Terminal";
/// The cut used inside a folder measured deeper.
const DEEPER_CUT: u64 = 10 * diskmap_core::MIB;

enum UserEvent {
    Ipc(String),
    Progress(String),
    Measured(Result<PathBuf, String>),
    /// A folder measured deeper: the new snapshot (already saved) and the folder.
    Deepened(Result<(Box<Snapshot>, PathBuf), String>),
    Toast(String),
}

type State = Arc<RwLock<Option<Arc<Model>>>>;

fn serve(state: &State, req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let model = state.read().map(|g| g.clone()).unwrap_or(None);
    let uri = req.uri();
    let r = handle(model.as_deref(), Mode::App, &Req { method: req.method().as_str(), path: uri.path(), query: uri.query().unwrap_or("") });
    let mut b = Response::builder().status(r.status);
    for (k, v) in r.headers {
        b = b.header(k, v);
    }
    b.body(Cow::Owned(r.body)).unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// Run a program with an argument vector (no shell), without waiting on the UI thread.
fn spawn(program: &str, args: Vec<OsString>) {
    let program = program.to_owned();
    std::thread::spawn(move || {
        match Command::new(&program).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(mut c) => {
                let _ = c.wait();
            }
            Err(e) => log::line(&format!("cannot run {program}: {e}")),
        }
    });
}

/// Copy on a worker thread, so a stuck `pbcopy` never freezes the window.
fn copy_async(bytes: Vec<u8>, proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let t = match copy(bytes) {
            Ok(()) => "Copied".to_string(),
            Err(e) => format!("Copy failed: {e}"),
        };
        let _ = proxy.send_event(UserEvent::Toast(t));
    });
}

fn copy(bytes: Vec<u8>) -> Result<(), String> {
    let mut c = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    c.stdin.take().ok_or("no stdin")?.write_all(&bytes).map_err(|e| e.to_string())?;
    c.wait().map_err(|e| e.to_string())?;
    Ok(())
}

/// The standard app menu, so Cmd-Q quits and Cmd-H hides. tao has no menus,
/// so this is set on NSApp directly. The items use AppKit's own `terminate:`
/// and `hide:` actions; nothing here reaches the page.
fn install_app_menu() {
    use objc2::{sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::ns_string;

    let Some(mtm) = MainThreadMarker::new() else {
        log::line("app menu not installed: not on the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let app_menu = NSMenu::new(mtm);
    // SAFETY: `orderFrontStandardAboutPanel:`, `hide:` and `terminate:` are NSApplication
    // actions taking one sender argument. The About panel reads Info.plist: version,
    // CFBundleVersion (the git revision) and NSHumanReadableCopyright (the commit hash).
    let about = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            ns_string!("About Disk Map"),
            Some(sel!(orderFrontStandardAboutPanel:)),
            ns_string!(""),
        )
    };
    app_menu.addItem(&about);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let hide = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), ns_string!("Hide Disk Map"), Some(sel!(hide:)), ns_string!("h"))
    };
    let quit = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), ns_string!("Quit Disk Map"), Some(sel!(terminate:)), ns_string!("q"))
    };
    app_menu.addItem(&hide);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&quit);
    let app_item = NSMenuItem::new(mtm);
    app_item.setSubmenu(Some(&app_menu));
    let bar = NSMenu::new(mtm);
    bar.addItem(&app_item);
    app.setMainMenu(Some(&bar));
}

fn load(path: &PathBuf) -> Result<Arc<Model>, String> {
    Ok(Arc::new(Model::new(Snapshot::load(path)?)))
}

pub fn run() -> Result<(), String> {
    let state: State = Arc::new(RwLock::new(None));
    if let Some(p) = store::latest() {
        match load(&p) {
            Ok(m) => *state.write().unwrap() = Some(m),
            Err(e) => log::line(&format!("cannot open snapshot: {e}")),
        }
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(crate::window_title())
        .with_inner_size(LogicalSize::new(1280.0, 900.0))
        .with_min_inner_size(LogicalSize::new(640.0, 480.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;

    let st = state.clone();
    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_custom_protocol("du".into(), move |_id, req| serve(&st, req))
        .with_ipc_handler(move |req: Request<String>| {
            // Only the page we serve may talk to Rust.
            if req.uri().scheme_str() == Some("du") && req.uri().host() == Some("localhost") {
                let _ = ipc_proxy.send_event(UserEvent::Ipc(req.into_body()));
            }
        })
        .with_navigation_handler(|url| url.starts_with(START))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_url(START)
        .build(&window)
        .map_err(|e| e.to_string())?;
    // Keys (Esc) go to the page from the start, without a first click.
    let _ = webview.focus();

    let cancel = Arc::new(AtomicBool::new(false));
    let mut measuring = false;
    let js = move |wv: &wry::WebView, f: &str, v: serde_json::Value| {
        // Only JSON-encoded data is passed to a fixed function.
        let _ = wv.evaluate_script(&format!("window.__du && window.__du.{f}({v})"));
    };

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            // After NSApp has finished launching, so nothing replaces the menu.
            Event::NewEvents(StartCause::Init) => install_app_menu(),
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                cancel.store(true, Ordering::Relaxed);
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Ipc(raw)) => {
                let msg = match actions::parse(&raw) {
                    Ok(m) => m,
                    Err(e) => {
                        log::line(&format!("IPC dropped: {e}"));
                        return;
                    }
                };
                match msg.act {
                    Act::CspViolation => log::line(&format!("CSP violation: {}", msg.detail)),
                    Act::JsError => log::line(&format!("page error: {}", msg.detail)),
                    Act::Cancel => cancel.store(true, Ordering::Relaxed),
                    Act::OpenFda => spawn(OPEN, vec![FDA.into()]),
                    Act::RevealSnapshots => {
                        if let Ok(d) = store::dir() {
                            let _ = std::fs::create_dir_all(&d);
                            spawn(OPEN, vec![d.into()]);
                        }
                    }
                    Act::Measure if !measuring => {
                        measuring = true;
                        cancel.store(false, Ordering::Relaxed);
                        js(&webview, "progress", serde_json::json!({"running": true, "text": "Starting\u{2026}"}));
                        let (proxy, cancel) = (proxy.clone(), cancel.clone());
                        std::thread::spawn(move || {
                            let r = (|| {
                                let home = store::home()?;
                                let p2 = proxy.clone();
                                let s = snapshot::measure_home(&home, &Options::for_home(&home), &cancel, &mut |p| {
                                    let _ = p2.send_event(UserEvent::Progress(format!(
                                        "{} folders, {} files, {} \u{b7} {}",
                                        p.dirs,
                                        p.files,
                                        fmt_bytes(p.bytes),
                                        p.current.to_string_lossy()
                                    )));
                                })
                                .map_err(|e| match e {
                                    WalkError::Cancelled => "Cancelled".to_string(),
                                    e => e.to_string(),
                                })?;
                                let path = store::new_path()?;
                                s.save(&path).map_err(|e| e.to_string())?;
                                store::prune(store::KEEP);
                                Ok(path)
                            })();
                            let _ = proxy.send_event(UserEvent::Measured(r));
                        });
                    }
                    Act::Measure => {}
                    Act::MeasureDeeper if !measuring => {
                        let model = state.read().map(|g| g.clone()).unwrap_or(None);
                        let Some(m) = model else { return };
                        let folder = match store::home().and_then(|h| actions::deeper_target(&m, &msg, &h)) {
                            Ok(f) => f,
                            Err(e) => {
                                js(&webview, "toast", e.into());
                                return;
                            }
                        };
                        measuring = true;
                        cancel.store(false, Ordering::Relaxed);
                        js(&webview, "progress", serde_json::json!({"running": true, "text": "Measuring deeper\u{2026}"}));
                        let (proxy, cancel) = (proxy.clone(), cancel.clone());
                        std::thread::spawn(move || {
                            let p2 = proxy.clone();
                            let r = snapshot::deepen(&m.snap, &folder, DEEPER_CUT, &cancel, &mut |p| {
                                let _ = p2.send_event(UserEvent::Progress(format!(
                                    "{} folders, {} files, {} \u{b7} {}",
                                    p.dirs,
                                    p.files,
                                    fmt_bytes(p.bytes),
                                    p.current.to_string_lossy()
                                )));
                            })
                            .and_then(|s| {
                                let path = store::new_path()?;
                                s.save(&path).map_err(|e| e.to_string())?;
                                store::prune(store::KEEP);
                                Ok((Box::new(s), folder))
                            });
                            let _ = proxy.send_event(UserEvent::Deepened(r));
                        });
                    }
                    Act::MeasureDeeper => js(&webview, "toast", "A measure is already running".into()),
                    _ => {
                        let model = state.read().map(|g| g.clone()).unwrap_or(None);
                        let Some(m) = model else { return };
                        match actions::plan(&m, &msg, TERMINAL) {
                            Ok(Plan::Open(args)) => spawn(OPEN, args),
                            Ok(Plan::Copy(b)) => copy_async(b, proxy.clone()),
                            Err(e) => js(&webview, "toast", e.into()),
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::Deepened(r)) => {
                measuring = false;
                match r {
                    Ok((s, folder)) => {
                        let m = Arc::new(Model::new(*s));
                        // stay on the folder: its id in the new snapshot
                        let url = match m.find_dir(&folder) {
                            Some(i) => format!("{START}?snap={}&view=n{}", m.generation(), m.view_of(i)),
                            None => START.to_string(),
                        };
                        *state.write().unwrap() = Some(m);
                        let _ = webview.load_url(&url);
                    }
                    Err(e) => {
                        js(&webview, "progress", serde_json::json!({"running": false, "text": ""}));
                        js(&webview, "toast", e.into());
                    }
                }
            }
            Event::UserEvent(UserEvent::Toast(text)) => js(&webview, "toast", text.into()),
            Event::UserEvent(UserEvent::Progress(text)) => {
                js(&webview, "progress", serde_json::json!({"running": true, "text": text}));
            }
            Event::UserEvent(UserEvent::Measured(r)) => {
                measuring = false;
                match r.and_then(|p| load(&p)) {
                    Ok(m) => {
                        *state.write().unwrap() = Some(m);
                        let _ = webview.load_url(START);
                    }
                    Err(e) => {
                        js(&webview, "progress", serde_json::json!({"running": false, "text": ""}));
                        js(&webview, "toast", e.into());
                    }
                }
            }
            _ => {}
        }
    });
}
