//! The snapshot file: one measure of the home folder, `/Applications`, Homebrew
//! and the volume. Names that are not UTF-8 keep their raw bytes in `*_b64`.

use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::b64;
use crate::rules::{Rule, Rules};
use crate::walk::{self, Node, NodeKind, Options, ProblemKind, Progress, WalkError};

/// Written by this build. Version 1 files still load: version 2 only adds
/// the optional `deeper` field.
pub const SCHEMA_VERSION: u32 = 2;

/// A folder measured again on its own with a smaller cut.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Deeper {
    /// Seconds since the Unix epoch.
    pub at: i64,
    /// The cut used inside this folder.
    pub min_node: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SNode {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_b64: Option<String>,
    pub size: u64,
    pub cand: u64,
    pub mtime: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Rule>,
    pub node: NodeKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deeper: Option<Deeper>,
}

impl SNode {
    pub fn name_os(&self) -> OsString {
        decode(&self.name, &self.name_b64).into_os_string()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SCand {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_b64: Option<String>,
    pub size: u64,
    pub kind: Rule,
    pub mtime: i64,
    pub is_dir: bool,
}

impl SCand {
    pub fn path_buf(&self) -> PathBuf {
        decode(&self.path, &self.path_b64)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SPath {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errno: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SOptions {
    /// `None`: no depth limit.
    #[serde(default)]
    pub max_depth: Option<usize>,
    pub min_node: u64,
    pub min_candidate: u64,
    pub one_device: bool,
    pub skipped_by_rule: Vec<SPath>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Volume {
    pub total: u64,
    pub free: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Timing {
    pub wall_ms: u64,
    pub dirs: u64,
    pub files: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub schema_version: u32,
    /// Seconds since the Unix epoch.
    pub measured_at: i64,
    /// Random per measure; ties page ids to this snapshot.
    pub generation: String,
    pub options: SOptions,
    pub volume: Volume,
    pub home_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_dir_b64: Option<String>,
    pub home: SNode,
    pub applications: u64,
    pub homebrew: u64,
    /// The measured parts add up to more than the used space (APFS clones, shared blocks).
    pub other_clamped: bool,
    pub candidates: Vec<SCand>,
    pub unreadable: Vec<SPath>,
    pub skipped_mounts: Vec<SPath>,
    pub timing: Timing,
}

fn encode(s: &OsStr) -> (String, Option<String>) {
    match s.to_str() {
        Some(u) => (u.to_owned(), None),
        None => (s.to_string_lossy().into_owned(), Some(b64::encode(s.as_bytes()))),
    }
}

fn decode(s: &str, raw: &Option<String>) -> PathBuf {
    match raw.as_deref().and_then(b64::decode) {
        Some(v) => PathBuf::from(OsStr::from_bytes(&v)),
        None => PathBuf::from(s),
    }
}

fn spath(p: &Path) -> SPath {
    let (path, path_b64) = encode(p.as_os_str());
    SPath { path, path_b64, errno: None, what: None }
}

fn snode(n: &Node) -> SNode {
    let (name, name_b64) = encode(&n.name);
    SNode {
        name,
        name_b64,
        size: n.size,
        cand: n.cand,
        mtime: n.mtime,
        kind: n.rule,
        node: n.kind,
        children: n.children.iter().map(snode).collect(),
        deeper: None,
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

fn problem(p: &walk::Problem) -> SPath {
    SPath {
        errno: Some(p.errno),
        what: Some(
            match p.kind {
                ProblemKind::ReadDir => "read_dir",
                ProblemKind::Stat => "stat",
                ProblemKind::Entry => "entry",
            }
            .into(),
        ),
        ..spath(&p.path)
    }
}

fn scand(c: &walk::Candidate) -> SCand {
    let (path, path_b64) = encode(c.path.as_os_str());
    SCand { path, path_b64, size: c.size, kind: c.rule, mtime: c.mtime, is_dir: c.is_dir }
}

/// Total and available bytes of the volume holding `p`.
pub fn volume_of(p: &Path) -> io::Result<Volume> {
    let c = CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid NUL-terminated path and s a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Volume { total: s.f_blocks as u64 * s.f_frsize as u64, free: s.f_bavail as u64 * s.f_frsize as u64 })
}

fn random_hex() -> String {
    let mut b = [0u8; 8];
    if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        b = (t ^ (std::process::id() as u64) << 32).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The total of a folder, with the same walker; 0 if it does not exist.
fn total_of(p: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<u64, WalkError> {
    let o = Options {
        max_depth: Some(0),
        min_node: u64::MAX,
        min_candidate: u64::MAX,
        one_device: true,
        skip: vec![],
        progress_every: Duration::from_millis(100),
    };
    match walk::measure(p, &Rules::for_home(Path::new("/nonexistent-home")), &o, cancel, progress) {
        Ok(m) => Ok(m.root.size),
        Err(WalkError::Root(_)) => Ok(0),
        Err(e) => Err(e),
    }
}

/// Measure a home folder, plus `/Applications` and `/opt/homebrew`.
pub fn measure_home(
    home: &Path,
    opts: &Options,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Snapshot, WalkError> {
    let t0 = Instant::now();
    let m = walk::measure(home, &Rules::for_home(home), opts, cancel, progress)?;
    let applications = total_of(Path::new("/Applications"), cancel, progress)?;
    let homebrew = total_of(Path::new("/opt/homebrew"), cancel, progress)?;
    let volume = volume_of(home).unwrap_or_default();
    Ok(from_measure(home, opts, &m, applications, homebrew, volume, t0.elapsed()))
}

/// A snapshot from a walk of `home` and the other totals.
pub fn from_measure(
    home: &Path,
    opts: &Options,
    m: &walk::Measure,
    applications: u64,
    homebrew: u64,
    volume: Volume,
    wall: Duration,
) -> Snapshot {
    let used = volume.total.saturating_sub(volume.free);
    let (home_dir, home_dir_b64) = encode(home.as_os_str());
    let mut root = snode(&m.root);
    root.name = "~ (home)".into();
    root.name_b64 = None;
    Snapshot {
        schema_version: SCHEMA_VERSION,
        measured_at: now(),
        generation: random_hex(),
        options: SOptions {
            max_depth: opts.max_depth,
            min_node: opts.min_node,
            min_candidate: opts.min_candidate,
            one_device: opts.one_device,
            skipped_by_rule: m.skipped_by_rule.iter().map(|p| spath(p)).collect(),
        },
        volume,
        home_dir,
        home_dir_b64,
        other_clamped: m.root.size + applications + homebrew > used,
        home: root,
        applications,
        homebrew,
        candidates: m.candidates.iter().map(scand).collect(),
        unreadable: m.problems.iter().map(problem).collect(),
        skipped_mounts: m.skipped_mounts.iter().map(|p| spath(p)).collect(),
        timing: Timing { wall_ms: wall.as_millis() as u64, dirs: m.dirs, files: m.files },
    }
}

/// Measure one folder of the snapshot again with the cut `min_node`, and
/// return a copy of the snapshot with that folder's subtree replaced.
///
/// - The folder's size change is carried up through every ancestor, so each
///   folder's children still sum to it; the rests are unchanged.
/// - Candidates, unreadable places and skipped folders inside it are replaced.
/// - The copy gets a new generation, so ids of the old one are stale.
/// - Hard links shared with files outside the folder may count once more
///   than in a full walk (the full walk counts them at the first path).
pub fn deepen(
    s: &Snapshot,
    folder: &Path,
    min_node: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Snapshot, String> {
    let home = s.home_path();
    let rel = folder.strip_prefix(&home).map_err(|_| "only folders in the home folder can be measured deeper")?;
    let mut idx = Vec::new();
    let mut n = &s.home;
    let mut inside = false;
    for c in rel.components() {
        let std::path::Component::Normal(name) = c else { return Err("refused: not a plain path".into()) };
        inside |= n.kind.is_some();
        let i = n
            .children
            .iter()
            .position(|k| k.node == NodeKind::Dir && k.name_os() == name)
            .ok_or("that folder is not in this snapshot")?;
        idx.push(i);
        n = &n.children[i];
    }
    if n.node != NodeKind::Dir {
        return Err("only folders can be measured deeper".into());
    }
    let mut opts = Options::for_home(&home);
    opts.max_depth = None;
    opts.min_node = min_node;
    opts.min_candidate = s.options.min_candidate;
    opts.one_device = s.options.one_device;
    let m = walk::measure_in(folder, &Rules::for_home(&home), &opts, inside, cancel, progress).map_err(|e| match e {
        WalkError::Cancelled => "Cancelled".to_string(),
        e => e.to_string(),
    })?;

    let mut new = snode(&m.root);
    new.name = n.name.clone();
    new.name_b64 = n.name_b64.clone();
    new.deeper = Some(Deeper { at: now(), min_node });
    let ds = new.size as i128 - n.size as i128;
    let dc = new.cand as i128 - n.cand as i128;
    let adj = |v: u64, d: i128| (v as i128 + d).max(0) as u64;

    let mut out = s.clone();
    let mut cur = &mut out.home;
    for &i in &idx {
        cur.size = adj(cur.size, ds);
        cur.cand = adj(cur.cand, dc);
        cur.mtime = cur.mtime.max(new.mtime);
        cur = &mut cur.children[i];
    }
    *cur = new;

    let under = |p: &Path| p.starts_with(folder);
    out.candidates.retain(|c| !under(&c.path_buf()));
    for c in out.candidates.iter_mut() {
        if folder.starts_with(c.path_buf()) {
            c.size = adj(c.size, ds); // a candidate holding the folder
        }
    }
    out.candidates.extend(m.candidates.iter().map(scand));
    out.candidates.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    out.unreadable.retain(|p| !under(&decode(&p.path, &p.path_b64)));
    out.unreadable.extend(m.problems.iter().map(problem));
    out.skipped_mounts.retain(|p| !under(&decode(&p.path, &p.path_b64)));
    out.skipped_mounts.extend(m.skipped_mounts.iter().map(|p| spath(p)));
    out.options.skipped_by_rule.retain(|p| !under(&decode(&p.path, &p.path_b64)));
    out.options.skipped_by_rule.extend(m.skipped_by_rule.iter().map(|p| spath(p)));
    let used = out.volume.total.saturating_sub(out.volume.free);
    out.other_clamped = out.home.size + out.applications + out.homebrew > used;
    out.schema_version = SCHEMA_VERSION;
    out.generation = random_hex();
    Ok(out)
}

impl Snapshot {
    pub fn home_path(&self) -> PathBuf {
        decode(&self.home_dir, &self.home_dir_b64)
    }

    /// Written whole to a temporary file next to `path`, then renamed into place.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(d) = path.parent() {
            fs::create_dir_all(d)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".tmp-{}", std::process::id()));
        // 0600: a snapshot lists the large paths in the home folder
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let _ = fs::remove_file(&tmp);
            let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            f.write_all(&serde_json::to_vec(self)?)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path)
    }

    pub fn load(path: &Path) -> Result<Snapshot, String> {
        let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::from_json(&bytes)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Snapshot, String> {
        #[derive(Deserialize)]
        struct Version {
            schema_version: Option<u32>,
        }
        let v: Version = serde_json::from_slice(bytes).map_err(|e| format!("not a Disk Map snapshot: {e}"))?;
        if !matches!(v.schema_version, Some(1 | SCHEMA_VERSION)) {
            return Err(format!(
                "snapshot format {:?} is not supported (this build reads {SCHEMA_VERSION})",
                v.schema_version
            ));
        }
        serde_json::from_slice(bytes).map_err(|e| format!("damaged snapshot: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_names_round_trip() {
        let raw = OsStr::from_bytes(b"/tmp/bad\xffname");
        let (s, b) = encode(raw);
        assert!(b.is_some());
        assert_eq!(decode(&s, &b).as_os_str(), raw);
        let (s, b) = encode(OsStr::new("/tmp/ok \u{e9}"));
        assert!(b.is_none());
        assert_eq!(decode(&s, &b), PathBuf::from("/tmp/ok \u{e9}"));
    }

    #[test]
    fn refuses_other_versions() {
        assert!(Snapshot::from_json(br#"{"schema_version":3}"#).unwrap_err().contains("not supported"));
        assert!(Snapshot::from_json(br#"{"schema_version":0}"#).unwrap_err().contains("not supported"));
        assert!(Snapshot::from_json(br#"{"home":{}}"#).unwrap_err().contains("not supported"));
        assert!(Snapshot::from_json(b"nope").is_err());
    }

    #[test]
    fn volume_reports_something() {
        let v = volume_of(Path::new("/")).unwrap();
        assert!(v.total > 0 && v.free <= v.total);
    }
}
