//! The app's log: ~/Library/Logs/Disk Map/diskmap.log.
//!
//! An app opened from Finder has no terminal, so stderr goes nowhere. Each line
//! goes to stderr and to this file. The file is created 0600 in a 0700 folder,
//! because page errors and refused actions can name your folders. When it
//! passes `MAX` bytes it is renamed to `diskmap.log.1` (one old file is kept).
//! Text from the page is escaped before it is written, so it can never add a
//! line, a control byte or a terminal escape to the log.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Size at which the log is rotated.
pub const MAX: u64 = 1024 * 1024;
/// Longest line written; longer text is cut.
const MAX_LINE: usize = 1000;

static LOCK: Mutex<()> = Mutex::new(());

pub fn dir() -> Option<PathBuf> {
    crate::store::home().ok().map(|h| h.join("Library/Logs/Disk Map"))
}

pub fn file() -> Option<PathBuf> {
    dir().map(|d| d.join("diskmap.log"))
}

/// Log one line: to stderr, and to the log file if it can be written.
pub fn line(msg: &str) {
    let text = clean(msg);
    eprintln!("diskmap: {text}");
    if let Some(f) = file() {
        let _ = append(&f, &text, SystemTime::now());
    }
}

/// One printable line: control bytes and non-ASCII escaped, then cut.
pub fn clean(msg: &str) -> String {
    let mut s: String = msg.escape_debug().collect();
    if s.len() > MAX_LINE {
        let mut end = MAX_LINE;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("…");
    }
    s
}

/// Append `text` (already cleaned) with a UTC timestamp, rotating first if needed.
pub fn append(path: &Path, text: &str, now: SystemTime) -> std::io::Result<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = path.parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    if fs::metadata(path).map(|m| m.len() >= MAX).unwrap_or(false) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        fs::rename(path, PathBuf::from(old))?;
    }
    let mut f = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    // A file made before this code, or by hand, is narrowed to 0600 too.
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    writeln!(f, "{} {text}", stamp(now))
}

/// `YYYY-MM-DDTHH:MM:SSZ` without a date crate.
pub fn stamp(t: SystemTime) -> String {
    let s = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (s / 86_400, s % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("diskmap-log-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn stamps_are_known_dates() {
        let at = |s| stamp(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(1_798_761_599), "2026-12-31T23:59:59Z");
    }

    #[test]
    fn page_text_cannot_forge_lines_or_escapes() {
        let c = clean("boom\n2026-01-01T00:00:00Z fake\r\x1b[31m");
        assert!(!c.chars().any(|ch| ch.is_control()), "{c:?}");
        assert!(c.contains("\\n") && c.contains("\\u{1b}"));
        assert!(clean(&"é".repeat(2000)).len() <= MAX_LINE + "…".len());
    }

    #[test]
    fn file_is_private_appends_and_rotates() {
        let d = tmp("rot");
        let f = d.join("Disk Map/diskmap.log");
        append(&f, "one", UNIX_EPOCH).unwrap();
        append(&f, "two", UNIX_EPOCH).unwrap();
        let body = fs::read_to_string(&f).unwrap();
        assert_eq!(body, "1970-01-01T00:00:00Z one\n1970-01-01T00:00:00Z two\n");
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(f.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);

        // A file at the limit is moved to .1 and a new one started.
        fs::write(&f, vec![b'x'; MAX as usize]).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        append(&f, "three", UNIX_EPOCH).unwrap();
        assert_eq!(fs::metadata(d.join("Disk Map/diskmap.log.1")).unwrap().len(), MAX);
        assert_eq!(fs::read_to_string(&f).unwrap(), "1970-01-01T00:00:00Z three\n");
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(&d);
    }
}
