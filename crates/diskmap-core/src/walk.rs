//! The walk: allocated size as `du -x` counts it, a kept tree, cleanup candidates.
//!
//! - Size is `st_blocks * 512`; folders' own blocks count, as in `du`.
//! - Symlinks are not followed (their own blocks count).
//! - An inode with `st_nlink > 1` is counted once, at the first path reached.
//!   Entries are visited in byte order of their names, so this is deterministic.
//! - One device only: folders on another device are listed, not entered.
//! - Explicit stack, no recursion; a cancel flag is checked once per folder.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::rules::{Rule, Rules};
use crate::{GIB, MIB};

#[derive(Clone, Debug)]
pub struct Options {
    /// Levels below the root kept in the tree; `None` keeps every level
    /// (the `min_node` cut then bounds the tree).
    pub max_depth: Option<usize>,
    /// Smallest node kept in the tree.
    pub min_node: u64,
    /// Smallest candidate listed.
    pub min_candidate: u64,
    /// Stay on the root's device, like `du -x`.
    pub one_device: bool,
    /// Folders never entered (exact paths).
    pub skip: Vec<PathBuf>,
    /// Shortest gap between two progress reports.
    pub progress_every: Duration,
}

impl Options {
    /// The defaults for measuring a home folder.
    pub fn for_home(home: &Path) -> Self {
        Options {
            max_depth: None,
            min_node: GIB,
            min_candidate: 100 * MIB,
            one_device: true,
            skip: vec![home.join("Library/CloudStorage"), home.join("Library/Mobile Documents")],
            progress_every: Duration::from_millis(100),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Dir,
    File,
    /// Everything in the parent not shown as its own child.
    Rest,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: OsString,
    pub size: u64,
    /// Bytes inside this node that belong to cleanup candidates.
    pub cand: u64,
    /// Newest file mtime inside (seconds since the epoch; 0 if none).
    pub mtime: i64,
    pub rule: Option<Rule>,
    pub kind: NodeKind,
    /// Sorted by size, largest first; a `Rest` child, if any, is last.
    /// When not empty, sizes sum exactly to `size`.
    pub children: Vec<Node>,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub size: u64,
    pub rule: Rule,
    pub mtime: i64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// A folder could not be listed (its own blocks are still counted).
    ReadDir,
    /// An entry could not be `lstat`ed (it is not counted).
    Stat,
    /// An entry of a listing could not be read.
    Entry,
}

#[derive(Clone, Debug)]
pub struct Problem {
    pub path: PathBuf,
    pub errno: i32,
    pub kind: ProblemKind,
}

#[derive(Clone, Copy, Debug)]
pub struct Progress<'a> {
    pub dirs: u64,
    pub files: u64,
    pub bytes: u64,
    pub current: &'a Path,
}

#[derive(Clone, Debug)]
pub struct Measure {
    pub root: Node,
    /// Largest first; disjoint (nothing inside a candidate is listed again).
    pub candidates: Vec<Candidate>,
    pub problems: Vec<Problem>,
    pub skipped_mounts: Vec<PathBuf>,
    pub skipped_by_rule: Vec<PathBuf>,
    pub dirs: u64,
    pub files: u64,
}

#[derive(Debug)]
pub enum WalkError {
    Cancelled,
    /// The root itself could not be read, or is not a folder.
    Root(io::Error),
}

impl std::fmt::Display for WalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalkError::Cancelled => write!(f, "cancelled"),
            WalkError::Root(e) => write!(f, "cannot read the folder to measure: {e}"),
        }
    }
}

impl std::error::Error for WalkError {}

struct Frame {
    path: PathBuf,
    depth: usize,
    /// Inside a candidate (this folder's own rule, or an ancestor's).
    inside: bool,
    rule: Option<Rule>,
    names: Vec<OsString>,
    idx: usize,
    total: u64,
    cand: u64,
    newest: i64,
    kids: Vec<Node>,
}

const REST_NAME: &str = "(smaller items)";

/// A folder at `depth` keeps children in the tree.
fn keeps(opts: &Options, depth: usize) -> bool {
    opts.max_depth.is_none_or(|d| depth < d)
}

fn errno(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(0)
}

/// Entry names of a folder, sorted by bytes. Entry-level errors are recorded.
fn list(path: &Path, problems: &mut Vec<Problem>) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for e in fs::read_dir(path)? {
        match e {
            Ok(e) => names.push(e.file_name()),
            Err(err) => problems.push(Problem { path: path.to_path_buf(), errno: errno(&err), kind: ProblemKind::Entry }),
        }
    }
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    Ok(names)
}

fn open_frame(
    path: PathBuf,
    depth: usize,
    inherited: bool,
    own: u64,
    rules: &Rules,
    problems: &mut Vec<Problem>,
) -> Frame {
    let names = match list(&path, problems) {
        Ok(n) => n,
        Err(e) => {
            problems.push(Problem { path: path.clone(), errno: errno(&e), kind: ProblemKind::ReadDir });
            Vec::new()
        }
    };
    let rule = if inherited {
        None
    } else {
        let set: HashSet<OsString> = names.iter().cloned().collect();
        rules.classify_dir(&path, &set)
    };
    Frame {
        path,
        depth,
        inside: inherited || rule.is_some(),
        rule,
        names,
        idx: 0,
        total: own,
        cand: 0,
        newest: 0,
        kids: Vec::new(),
    }
}

/// Close a folder: its candidate entry, its `Rest` child, its node.
fn finish(f: Frame, opts: &Options, cands: &mut Vec<Candidate>) -> Node {
    let mut cand = f.cand;
    if let Some(rule) = f.rule {
        cand = f.total;
        if f.total >= opts.min_candidate {
            cands.push(Candidate { path: f.path.clone(), size: f.total, rule, mtime: f.newest, is_dir: true });
        }
    }
    let mut kids = f.kids;
    if !kids.is_empty() {
        kids.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.as_bytes().cmp(b.name.as_bytes())));
        let size: u64 = kids.iter().map(|k| k.size).sum();
        let kcand: u64 = kids.iter().map(|k| k.cand).sum();
        let rest = f.total - size; // kids are disjoint parts of the folder
        if rest > 0 {
            kids.push(Node {
                name: REST_NAME.into(),
                size: rest,
                cand: cand.saturating_sub(kcand).min(rest),
                mtime: f.newest,
                rule: None,
                kind: NodeKind::Rest,
                children: Vec::new(),
            });
        }
    }
    let name = f.path.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| f.path.clone().into_os_string());
    Node { name, size: f.total, cand, mtime: f.newest, rule: f.rule, kind: NodeKind::Dir, children: kids }
}

/// Measure `root`. `rules` decides candidates; `progress` is called at most
/// once per `opts.progress_every`, and once at the end.
pub fn measure(
    root: &Path,
    rules: &Rules,
    opts: &Options,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Measure, WalkError> {
    measure_in(root, rules, opts, false, cancel, progress)
}

/// As `measure`, for a folder that may lie inside a candidate (`inside`):
/// then nothing in it is listed as a candidate again, as in a full walk.
pub fn measure_in(
    root: &Path,
    rules: &Rules,
    opts: &Options,
    inside: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Measure, WalkError> {
    let md = fs::symlink_metadata(root).map_err(WalkError::Root)?;
    if !md.is_dir() {
        return Err(WalkError::Root(io::Error::new(io::ErrorKind::InvalidInput, "not a folder")));
    }
    if let Err(e) = fs::read_dir(root) {
        return Err(WalkError::Root(e));
    }
    let dev = md.dev();
    let mut problems = Vec::new();
    let mut cands = Vec::new();
    let mut skipped_mounts = Vec::new();
    let mut skipped_by_rule = Vec::new();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let (mut dirs, mut files, mut bytes) = (1u64, 0u64, md.blocks() * 512);
    let mut last = Instant::now();
    let mut stack = vec![open_frame(root.to_path_buf(), 0, inside, md.blocks() * 512, rules, &mut problems)];

    loop {
        let top = stack.last_mut().expect("stack holds the root until the end");
        if top.idx < top.names.len() {
            let name = top.names[top.idx].clone();
            top.idx += 1;
            let path = top.path.join(&name);
            let md = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    problems.push(Problem { path, errno: errno(&e), kind: ProblemKind::Stat });
                    continue;
                }
            };
            if md.is_dir() {
                if opts.one_device && md.dev() != dev {
                    skipped_mounts.push(path);
                    continue;
                }
                if opts.skip.iter().any(|s| *s == path) {
                    skipped_by_rule.push(path);
                    continue;
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err(WalkError::Cancelled);
                }
                dirs += 1;
                let own = md.blocks() * 512;
                bytes += own;
                let (depth, inherited) = (top.depth + 1, top.inside);
                if last.elapsed() >= opts.progress_every {
                    progress(&Progress { dirs, files, bytes, current: &path });
                    last = Instant::now();
                }
                let f = open_frame(path, depth, inherited, own, rules, &mut problems);
                stack.push(f);
            } else {
                files += 1;
                if md.nlink() > 1 && !seen.insert((md.dev(), md.ino())) {
                    continue;
                }
                let b = md.blocks() * 512;
                bytes += b;
                top.total += b;
                top.newest = top.newest.max(md.mtime());
                let frule = if top.inside { None } else { rules.classify_file(&path, b) };
                let is_cand = top.inside || frule.is_some();
                if is_cand {
                    top.cand += b;
                }
                if let Some(rule) = frule {
                    if b >= opts.min_candidate {
                        cands.push(Candidate { path: path.clone(), size: b, rule, mtime: md.mtime(), is_dir: false });
                    }
                }
                if keeps(opts, top.depth) && b >= opts.min_node {
                    top.kids.push(Node {
                        name,
                        size: b,
                        cand: if is_cand { b } else { 0 },
                        mtime: md.mtime(),
                        rule: frule,
                        kind: NodeKind::File,
                        children: Vec::new(),
                    });
                }
            }
        } else {
            let f = stack.pop().expect("non-empty");
            let node = finish(f, opts, &mut cands);
            match stack.last_mut() {
                None => {
                    progress(&Progress { dirs, files, bytes, current: root });
                    cands.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
                    return Ok(Measure {
                        root: node,
                        candidates: cands,
                        problems,
                        skipped_mounts,
                        skipped_by_rule,
                        dirs,
                        files,
                    });
                }
                Some(p) => {
                    p.total += node.size;
                    p.cand += node.cand;
                    p.newest = p.newest.max(node.mtime);
                    if keeps(opts, p.depth) && node.size >= opts.min_node {
                        p.kids.push(node);
                    }
                }
            }
        }
    }
}
