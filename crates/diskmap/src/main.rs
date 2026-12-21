//! `diskmap`: with no argument (or launched from Finder) it opens the app.

mod app;
mod log;
mod store;
#[cfg(feature = "web")]
mod web;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use diskmap_core::render::fmt_bytes;
use diskmap_core::snapshot;
use diskmap_core::walk::Options;

/// The git revision (commit count) this build came from, or "unknown".
pub const GIT_REV: &str = env!("DISKMAP_GIT_REV");
/// The commit hash (12 characters), with "+changes" if tracked files differed from it.
pub const GIT_HASH: &str = env!("DISKMAP_GIT_HASH");

/// `0.1.0 r16 7e07d8dc94b2`: version, revision and hash, as `--version` prints them
/// after the name (and `cargo xtask bundle` reads them for Info.plist).
pub fn build_id() -> String {
    format!("{} r{GIT_REV} {GIT_HASH}", env!("CARGO_PKG_VERSION"))
}

/// The window title: `Disk Map 0.1.0 · r16 · 7e07d8dc94b2`.
pub fn window_title() -> String {
    format!("Disk Map {} · r{GIT_REV} · {GIT_HASH}", env!("CARGO_PKG_VERSION"))
}

pub const HELP: &str = "\
Disk Map: where the space on this Mac goes. It never deletes anything.

Usage:
  diskmap                       open the app
  diskmap measure [OPTIONS]     measure the home folder and save a snapshot
  diskmap serve [--snapshot FILE]
                                show the map in your browser, served on
                                127.0.0.1 only (this Mac); prints a link with
                                a one-time key. There is no option to serve
                                other machines.
  diskmap --help                show this help
  diskmap --version             show the version, git revision and commit

Options for measure:
  --out FILE        where to write the snapshot
                    (default: ~/Library/Application Support/Disk Map/snapshots/)
  --depth N         keep at most N levels below the home folder (default: no limit)
  --min-size SIZE   smallest item kept in the map, e.g. 1G, 500M (default: 1G);
                    smaller items are shown together as \"(smaller items)\"

Options for serve:
  --snapshot FILE   the snapshot to show (default: the newest saved one)
";

#[derive(Debug, PartialEq, Default)]
struct MeasureArgs {
    out: Option<PathBuf>,
    depth: Option<usize>,
    min_size: Option<u64>,
}

#[derive(Debug, PartialEq)]
enum Cmd {
    App,
    Measure(MeasureArgs),
    Serve { snapshot: Option<PathBuf> },
    Help,
    Version,
}

fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Cmd, String> {
    use lexopt::prelude::*;
    let mut p = lexopt::Parser::from_args(args);
    let mut cmd = Cmd::App;
    while let Some(arg) = p.next().map_err(|e| e.to_string())? {
        match arg {
            Long("help") | Short('h') => return Ok(Cmd::Help),
            Long("version") => return Ok(Cmd::Version),
            Value(v) if cmd == Cmd::App && v == "measure" => cmd = Cmd::Measure(MeasureArgs::default()),
            Value(v) if cmd == Cmd::App && v == "serve" => cmd = Cmd::Serve { snapshot: None },
            Long("snapshot") if matches!(cmd, Cmd::Serve { .. }) => {
                let v = p.value().map_err(|e| e.to_string())?;
                cmd = Cmd::Serve { snapshot: Some(v.into()) };
            }
            Long("out") if matches!(cmd, Cmd::Measure(_)) => {
                let v = p.value().map_err(|e| e.to_string())?;
                if let Cmd::Measure(a) = &mut cmd {
                    a.out = Some(v.into());
                }
            }
            Long("depth") if matches!(cmd, Cmd::Measure(_)) => {
                let v = p.value().map_err(|e| e.to_string())?;
                let s = v.to_str().ok_or("--depth: not a number")?;
                let n: usize = s.parse().map_err(|_| format!("--depth: {s:?} is not a whole number"))?;
                if n == 0 {
                    return Err("--depth must be at least 1".into());
                }
                if let Cmd::Measure(a) = &mut cmd {
                    a.depth = Some(n);
                }
            }
            Long("min-size") if matches!(cmd, Cmd::Measure(_)) => {
                let v = p.value().map_err(|e| e.to_string())?;
                let n = diskmap_core::parse_size(v.to_str().ok_or("--min-size: not a size")?)
                    .map_err(|e| format!("--min-size: {e}"))?;
                if let Cmd::Measure(a) = &mut cmd {
                    a.min_size = Some(n);
                }
            }
            // old macOS passes -psn_0_NNN when launching from Finder
            Short('p') if cmd == Cmd::App => {
                let _ = p.optional_value();
            }
            _ => return Err(format!("{}; see --help", arg.unexpected())),
        }
    }
    Ok(cmd)
}

fn main() {
    let r = match parse(std::env::args_os().skip(1)) {
        Ok(Cmd::Help) => {
            print!("{HELP}");
            Ok(())
        }
        Ok(Cmd::Version) => {
            println!("diskmap {}", build_id());
            Ok(())
        }
        Ok(Cmd::Measure(a)) => measure(a),
        #[cfg(feature = "web")]
        Ok(Cmd::Serve { snapshot }) => web::run(snapshot),
        #[cfg(not(feature = "web"))]
        Ok(Cmd::Serve { .. }) => Err("this build has no web server (built without the `web` feature)".into()),
        Ok(Cmd::App) => app::run(),
        Err(e) => Err(e),
    };
    if let Err(e) = r {
        eprintln!("diskmap: {e}");
        std::process::exit(2);
    }
}

fn measure(args: MeasureArgs) -> Result<(), String> {
    let home = store::home()?;
    let cancel = AtomicBool::new(false);
    let t0 = Instant::now();
    let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let mut opts = Options::for_home(&home);
    opts.max_depth = args.depth;
    if let Some(m) = args.min_size {
        opts.min_node = m;
    }
    let out = args.out;
    let s = snapshot::measure_home(&home, &opts, &cancel, &mut |p| {
        if tty {
            eprint!("\r\x1b[K{} folders, {} files, {}", p.dirs, p.files, fmt_bytes(p.bytes));
            let _ = std::io::stderr().flush();
        }
    })
    .map_err(|e| e.to_string())?;
    if tty {
        eprintln!();
    }
    let path = match out {
        Some(p) => p,
        None => store::new_path()?,
    };
    s.save(&path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    if path.starts_with(store::dir()?) {
        store::prune(store::KEEP);
    }
    println!(
        "measured {} in {:.1} s: {} folders, {} files, {} candidates, {} unreadable -> {}",
        fmt_bytes(s.home.size),
        t0.elapsed().as_secs_f64(),
        s.timing.dirs,
        s.timing.files,
        s.candidates.len(),
        s.unreadable.len(),
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Cmd, String> {
        parse(a.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn commands() {
        assert_eq!(p(&[]), Ok(Cmd::App));
        assert_eq!(p(&["-psn_0_12345"]), Ok(Cmd::App));
        let out = |o: &str| MeasureArgs { out: Some(o.into()), ..Default::default() };
        assert_eq!(p(&["measure"]), Ok(Cmd::Measure(MeasureArgs::default())));
        assert_eq!(p(&["measure", "--out", "x.json"]), Ok(Cmd::Measure(out("x.json"))));
        assert_eq!(p(&["measure", "--out=x.json"]), Ok(Cmd::Measure(out("x.json"))));
        assert_eq!(
            p(&["measure", "--depth", "6", "--min-size", "500M"]),
            Ok(Cmd::Measure(MeasureArgs { out: None, depth: Some(6), min_size: Some(500 << 20) }))
        );
        for bad in [&["measure", "--depth", "0"][..], &["measure", "--depth", "x"], &["measure", "--min-size", "1.5G"], &["--depth", "3"]] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
        assert_eq!(p(&["--help"]), Ok(Cmd::Help));
        assert_eq!(p(&["--version"]), Ok(Cmd::Version));
        assert!(p(&["--out", "x"]).is_err(), "--out only after measure");
        assert_eq!(p(&["serve"]), Ok(Cmd::Serve { snapshot: None }));
        assert_eq!(p(&["serve", "--snapshot", "s.json"]), Ok(Cmd::Serve { snapshot: Some("s.json".into()) }));
        // local only: no option can change the address or port
        for bad in ["--host", "--bind", "--port", "--address", "--listen", "--addr"] {
            assert!(p(&["serve", bad, "0.0.0.0"]).is_err(), "{bad}");
        }
        assert!(p(&["--snapshot", "x"]).is_err(), "--snapshot only after serve");
        assert!(p(&["measure", "--bogus"]).is_err());
        assert!(p(&["measure", "--out"]).is_err());
    }

    /// The embedded revision and hash are this checkout's (known answer: git itself).
    #[test]
    fn build_id_matches_git() {
        let git = |a: &[&str]| {
            let o = std::process::Command::new("git").args(a).output().expect("git");
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        assert_eq!(GIT_REV, git(&["rev-list", "--count", "HEAD"]));
        let head = git(&["rev-parse", "--short=12", "HEAD"]);
        assert!(GIT_HASH == head || GIT_HASH == format!("{head}+changes"), "{GIT_HASH} vs {head}");
        let id = build_id();
        let f: Vec<&str> = id.split_whitespace().collect();
        assert_eq!(f, [env!("CARGO_PKG_VERSION"), &format!("r{GIT_REV}"), GIT_HASH]);
        assert!(window_title().contains(GIT_HASH) && window_title().contains(&format!("r{GIT_REV}")));
    }

    /// Every option and command the parser accepts appears in --help.
    #[test]
    fn help_lists_everything_the_parser_accepts() {
        for word in ["measure", "--out", "--depth", "--min-size", "serve", "--snapshot", "--help", "--version"] {
            assert!(HELP.contains(word), "{word} missing from --help");
        }
    }
}
