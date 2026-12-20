//! Where snapshots live: ~/Library/Application Support/Disk Map/snapshots/.

use std::fs;
use std::path::PathBuf;


/// Snapshots kept; older ones (only files this app named) are deleted.
pub const KEEP: usize = 10;

pub fn home() -> Result<PathBuf, String> {
    let h = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
    if !h.is_absolute() {
        return Err("HOME is not an absolute path".into());
    }
    // The real path: snapshot paths must resolve to themselves, and actions
    // check that to catch a parent folder swapped for a symlink.
    h.canonicalize().map_err(|e| format!("HOME cannot be resolved: {e}"))
}

pub fn dir() -> Result<PathBuf, String> {
    Ok(home()?.join("Library/Application Support/Disk Map/snapshots"))
}

fn ours(name: &str) -> bool {
    name.len() == "snapshot-0000000000.json".len()
        && name.starts_with("snapshot-")
        && name.ends_with(".json")
        && name[9..19].bytes().all(|b| b.is_ascii_digit())
}

fn list() -> Vec<PathBuf> {
    let Ok(d) = dir() else { return vec![] };
    let mut v: Vec<PathBuf> = fs::read_dir(&d)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(ours))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// A new file name, named by the time it is written so the newest sorts last.
/// A deeper measure is saved as a new file, never over the one it came from.
pub fn new_path() -> Result<PathBuf, String> {
    let d = dir()?;
    let mut t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Some(last) = list().last().and_then(|p| p.file_name()?.to_str()?.get(9..19)?.parse::<u64>().ok()) {
        t = t.max(last + 1);
    }
    Ok(d.join(format!("snapshot-{t:010}.json")))
}

pub fn latest() -> Option<PathBuf> {
    list().pop()
}

pub fn prune(keep: usize) {
    let v = list();
    if v.len() > keep {
        for p in &v[..v.len() - keep] {
            let _ = fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_our_names_are_touched() {
        assert!(super::ours("snapshot-1797000000.json"));
        for n in ["snapshot-1797000000.json.tmp-1", "snapshot-x797000000.json", "notes.json", "snapshot-17970000000.json"] {
            assert!(!super::ours(n), "{n}");
        }
    }
}
