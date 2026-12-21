//! `cargo xtask bundle [--sign IDENTITY] [--hardened]`: build `target/bundle/Disk Map.app`.
//! `cargo xtask version`: print the workspace version (used by `tools/release.sh`).
//!
//! - release build of `diskmap`, copied to `Contents/MacOS/diskmap`
//! - `Info.plist`
//! - `AppIcon.icns`: a treemap drawn in Rust at every iconset size, packed by `iconutil`
//! - signed with `codesign`: the identity from `--sign` or `DISKMAP_SIGN_ID`, else ad hoc
//!   (an ad hoc signature changes with every build, so macOS may ask for access again)
//! - `--hardened`: hardened runtime and a secure timestamp, as notarization requires

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use diskmap_core::layout::{squarify, Rect};

const NAME: &str = "Disk Map";
const BUNDLE_ID: &str = "com.cschin.diskmap";
const MIN_MACOS: &str = "12.0";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("bundle") => {
            let (mut sign, mut hardened) = (None, false);
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--sign" => sign = Some(it.next().cloned().unwrap_or_else(|| die("--sign needs an identity"))),
                    "--hardened" => hardened = true,
                    a => die(&format!("unexpected argument {a:?}")),
                }
            }
            bundle(sign.or_else(|| std::env::var("DISKMAP_SIGN_ID").ok()), hardened)
        }
        Some("version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("icon") => args.get(1).ok_or("usage: cargo xtask icon OUT.png".to_string()).and_then(|p| write_png(Path::new(p), 1024)),
        _ => Err("usage: cargo xtask bundle [--sign IDENTITY] [--hardened] | cargo xtask icon OUT.png | cargo xtask version".into()),
    };
    if let Err(e) = r {
        die(&e);
    }
}

fn die(e: &str) -> ! {
    eprintln!("xtask: {e}");
    std::process::exit(2)
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let st = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if st.success() { Ok(()) } else { Err(format!("{cmd:?} failed: {st}")) }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn bundle(sign: Option<String>, hardened: bool) -> Result<(), String> {
    let root = root();
    run(Command::new(std::env::var("CARGO").unwrap_or("cargo".into())).current_dir(&root).args(["build", "--release", "-p", "diskmap"]))?;
    let out = root.join("target/bundle");
    let app = out.join(format!("{NAME}.app"));
    let _ = fs::remove_dir_all(&app);
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).map_err(|e| e.to_string())?;
    fs::create_dir_all(contents.join("Resources")).map_err(|e| e.to_string())?;
    fs::copy(root.join("target/release/diskmap"), contents.join("MacOS/diskmap")).map_err(|e| e.to_string())?;
    let (rev, hash) = build_id(&root.join("target/release/diskmap"))?;
    fs::write(contents.join("Info.plist"), info_plist(&rev, &hash)).map_err(|e| e.to_string())?;
    run(Command::new("/usr/bin/plutil").arg("-lint").arg(contents.join("Info.plist")))?;

    // iconutil refused the iconset inside the sandbox; the .icns container is
    // simple, so it is written here: PNG entries of the modern types.
    fs::write(contents.join("Resources/AppIcon.icns"), icns()?).map_err(|e| e.to_string())?;

    let id = sign.unwrap_or_else(|| {
        eprintln!("xtask: no signing identity (--sign or DISKMAP_SIGN_ID): signing ad hoc. Full Disk Access may need granting again after each build.");
        "-".into()
    });
    let mut cs = Command::new("/usr/bin/codesign");
    cs.args(["--force", "--sign", &id]);
    if hardened {
        // Notarization needs the hardened runtime and a secure timestamp (which contacts Apple).
        cs.args(["--options", "runtime", "--timestamp"]);
    } else {
        cs.arg("--timestamp=none");
    }
    run(cs.arg(&app))?;
    run(Command::new("/usr/bin/codesign").args(["--verify", "--strict", "--verbose=1"]).arg(&app))?;
    println!("built {}", app.display());
    Ok(())
}

/// The git revision and hash the built binary carries (`diskmap --version` prints
/// `diskmap 0.1.0 r16 7e07d8dc94b2`), so the About panel names the same build as the
/// window title. Revision "unknown" becomes 0, as CFBundleVersion must be a number.
fn build_id(bin: &Path) -> Result<(String, String), String> {
    let out = Command::new(bin).arg("--version").output().map_err(|e| format!("{}: {e}", bin.display()))?;
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    parse_build_id(&s).ok_or(format!("cannot read the build id from {s:?}"))
}

fn parse_build_id(s: &str) -> Option<(String, String)> {
    let f: Vec<&str> = s.split_whitespace().collect();
    let ["diskmap", v, rev, hash] = f[..] else { return None };
    if v != env!("CARGO_PKG_VERSION") {
        return None;
    }
    let rev = rev.strip_prefix('r')?;
    let rev = if rev.bytes().all(|b| b.is_ascii_digit()) && !rev.is_empty() { rev } else { "0" };
    if !hash.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+') {
        return None;
    }
    Some((rev.to_string(), hash.to_string()))
}

fn info_plist(rev: &str, hash: &str) -> String {
    let v = env!("CARGO_PKG_VERSION");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>{NAME}</string>
  <key>CFBundleDisplayName</key><string>{NAME}</string>
  <key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>
  <key>CFBundleExecutable</key><string>diskmap</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{v}</string>
  <key>CFBundleVersion</key><string>{rev}</string>
  <key>NSHumanReadableCopyright</key><string>Revision {rev} · commit {hash}
Copyright © 2026 cschin · MIT License</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>{MIN_MACOS}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSDesktopFolderUsageDescription</key><string>Disk Map measures how much space your folders use. It never changes or deletes files.</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Disk Map measures how much space your folders use. It never changes or deletes files.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Disk Map measures how much space your folders use. It never changes or deletes files.</string>
</dict>
</plist>
"#
    )
}

const COLORS: [[u8; 3]; 6] = [[0x4e, 0x79, 0xa7], [0xf2, 0x8e, 0x2b], [0x59, 0xa1, 0x4f], [0xe1, 0x57, 0x59], [0x76, 0xb7, 0xb2], [0xed, 0xc9, 0x48]];

/// True when (x, y) lies inside the rectangle (x0, y0)–(x1, y1) with corners of radius `r`.
fn in_rounded(x: f64, y: f64, x0: f64, y0: f64, x1: f64, y1: f64, r: f64) -> bool {
    let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let (cx, cy) = (x.clamp(x0 + r, x1 - r), y.clamp(y0 + r, y1 - r));
    (x - cx).hypot(y - cy) <= r
}

/// A treemap of rounded tiles on a dark rounded square, on the macOS icon grid (content ~80%).
fn pixel(x: f64, y: f64, tiles: &[(usize, Rect)]) -> [f64; 4] {
    let (m, r) = (0.1, 0.18); // margin, corner radius (unit coords)
    if !in_rounded(x, y, m, m, 1.0 - m, 1.0 - m, r) {
        return [0.0; 4];
    }
    let (gap, tr) = (0.012, 0.03); // gap between tiles, tile corner radius
    for (i, t) in tiles {
        if in_rounded(x, y, t.x + gap, t.y + gap, t.x + t.w - gap, t.y + t.h - gap, tr) {
            let c = COLORS[*i % COLORS.len()];
            return [c[0] as f64, c[1] as f64, c[2] as f64, 255.0];
        }
    }
    [0x26 as f64, 0x26 as f64, 0x2a as f64, 255.0]
}

fn icon_rgba(px: u32) -> Vec<u8> {
    // inset enough that no tile corner reaches the rounded corners
    let inner = Rect::new(0.1 + 0.06, 0.1 + 0.06, 0.8 - 0.12, 0.8 - 0.12);
    let tiles = squarify(&[40, 24, 14, 10, 7, 5], inner);
    let ss = 4; // 4x4 supersampling for smooth edges
    let mut out = Vec::with_capacity((px * px * 4) as usize);
    for py in 0..px {
        for pxx in 0..px {
            let mut acc = [0.0; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (pxx as f64 + (sx as f64 + 0.5) / ss as f64) / px as f64;
                    let y = (py as f64 + (sy as f64 + 0.5) / ss as f64) / px as f64;
                    let p = pixel(x, y, &tiles);
                    let a = p[3] / 255.0;
                    for k in 0..3 {
                        acc[k] += p[k] * a; // premultiplied
                    }
                    acc[3] += p[3];
                }
            }
            let n = (ss * ss) as f64;
            let a = acc[3] / n;
            for k in 0..3 {
                out.push(if a > 0.0 { (acc[k] / n / (a / 255.0)).round().min(255.0) as u8 } else { 0 });
            }
            out.push(a.round() as u8);
        }
    }
    out
}

/// `icns` container: magic, total length, then (type, length, PNG) entries.
fn icns() -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (ty, px) in [(b"ic07", 128u32), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512)] {
        let png = png_bytes(px)?;
        body.extend_from_slice(ty);
        body.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend(body);
    Ok(out)
}

fn png_bytes(px: u32) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut v, px, px);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&icon_rgba(px)).map_err(|e| e.to_string())?;
    }
    Ok(v)
}

fn write_png(path: &Path, px: u32) -> Result<(), String> {
    let f = fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), px, px);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&icon_rgba(px)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_id_parsing() {
        let v = env!("CARGO_PKG_VERSION");
        let ok = |s: String| parse_build_id(&s);
        assert_eq!(ok(format!("diskmap {v} r16 7e07d8dc94b2\n")), Some(("16".into(), "7e07d8dc94b2".into())));
        assert_eq!(ok(format!("diskmap {v} r16 7e07d8dc94b2+changes")), Some(("16".into(), "7e07d8dc94b2+changes".into())));
        assert_eq!(ok(format!("diskmap {v} runknown unknown")), Some(("0".into(), "unknown".into())));
        assert_eq!(ok("diskmap 9.9.9 r1 abc".into()), None, "another version");
        assert_eq!(ok(format!("diskmap {v} r1 <b>")), None, "markup in the hash");
        assert_eq!(ok(format!("diskmap {v}")), None);
        let p = info_plist("16", "7e07d8dc94b2");
        assert!(p.contains("<key>CFBundleVersion</key><string>16</string>"));
        assert!(p.contains("commit 7e07d8dc94b2"));
    }
}
