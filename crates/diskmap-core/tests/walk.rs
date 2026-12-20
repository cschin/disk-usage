//! Known-answer trees built in a temporary folder, checked against block sums
//! and against `/usr/bin/du`.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use diskmap_core::rules::{Rule, Rules};
use diskmap_core::walk::{measure, Measure, Node, NodeKind, Options, ProblemKind, WalkError};

static N: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir()
            .join(format!("diskmap-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p.canonicalize().unwrap())
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = Command::new("chmod").arg("-R").arg("u+rwx").arg(&self.0).status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(p: &Path, bytes: usize) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = File::create(p).unwrap();
    f.write_all(&vec![7u8; bytes]).unwrap();
    f.sync_all().unwrap();
}

fn blocks(p: &Path) -> u64 {
    fs::symlink_metadata(p).unwrap().blocks() * 512
}

/// Small thresholds so a test tree of a few MiB exercises the tree and candidate logic.
fn opts() -> Options {
    Options {
        max_depth: Some(4),
        min_node: 1 << 20,
        min_candidate: 64 << 10,
        one_device: true,
        skip: vec![],
        progress_every: Duration::from_millis(0),
    }
}

fn run(root: &Path, o: &Options) -> Measure {
    let cancel = AtomicBool::new(false);
    measure(root, &Rules::for_home(root), o, &cancel, &mut |_| {}).unwrap()
}

fn du_k(root: &Path) -> u64 {
    let out = Command::new("/usr/bin/du").arg("-skx").arg(root).output().unwrap();
    let s = String::from_utf8(out.stdout).unwrap();
    s.split_whitespace().next().unwrap().parse().unwrap()
}

/// Every node with children: children sum to it, Rest last.
fn check_sums(n: &Node) {
    if !n.children.is_empty() {
        let s: u64 = n.children.iter().map(|c| c.size).sum();
        assert_eq!(s, n.size, "children of {:?} sum to it", n.name);
        let c: u64 = n.children.iter().map(|c| c.cand).sum();
        assert!(c <= n.cand, "candidate bytes of {:?}", n.name);
        for (i, k) in n.children.iter().enumerate() {
            if k.kind == NodeKind::Rest {
                assert_eq!(i, n.children.len() - 1, "Rest is last");
            }
        }
    }
    n.children.iter().for_each(check_sums);
}

/// Ordinary files, a hard link, a symlink, a sparse file and candidates.
fn build(t: &Path) {
    write(&t.join("proj/src/a.bin"), 1_500_000);
    write(&t.join("proj/target/debug/app"), 300_000);
    write(&t.join("web/node_modules/x/index.js"), 200_000);
    write(&t.join("web/node_modules/y/node_modules/z.js"), 100_000);
    write(&t.join("build/out.o"), 120_000);
    write(&t.join("build/CACHEDIR.TAG"), 10);
    write(&t.join("Downloads/movie.mp4"), 90_000);
    write(&t.join("Downloads/a.iso.part"), 70_000);
    write(&t.join("data/big.dat"), 1_200_000);
    fs::hard_link(t.join("data/big.dat"), t.join("proj/big-link.dat")).unwrap();
    symlink(t.join("data/big.dat"), t.join("proj/big-symlink")).unwrap();
    let f = File::create(t.join("data/sparse.img")).unwrap();
    f.set_len(1 << 30).unwrap(); // 1 GiB apparent, ~0 allocated
}

#[test]
fn sizes_equal_block_sums_and_du() {
    let t = Tmp::new();
    build(&t.0);
    let m = run(&t.0, &opts());
    assert_eq!(m.root.size.div_ceil(1024), du_k(&t.0), "total equals du -skx");
    check_sums(&m.root);
    let big = blocks(&t.0.join("data/big.dat"));
    let data = m.root.children.iter().find(|c| c.name == "data").expect("data kept (>= 1 MiB)");
    assert!(data.size >= big, "first path in byte order (data < proj) gets the hard-linked bytes");
    let proj = m.root.children.iter().find(|c| c.name == "proj").expect("proj kept");
    assert!(proj.size < big + 1_500_000 + 400_000, "proj does not count the hard link again");
    assert!(m.root.size < 8 << 20, "sparse file is not counted at its apparent size");
    assert!(m.problems.is_empty(), "{:?}", m.problems);
}

#[test]
fn candidates_follow_rules_and_are_disjoint() {
    let t = Tmp::new();
    build(&t.0);
    let m = run(&t.0, &opts());
    let rel = |p: &Path| p.strip_prefix(&t.0).unwrap().to_string_lossy().into_owned();
    let got: Vec<(String, Rule)> = m.candidates.iter().map(|c| (rel(&c.path), c.rule)).collect();
    let has = |p: &str, r: Rule| got.iter().any(|(q, s)| q == p && *s == r);
    assert!(has("proj/target", Rule::CargoTarget), "{got:?}");
    assert!(has("web/node_modules", Rule::Cache), "{got:?}");
    assert!(has("build", Rule::CacheDirTag), "{got:?}");
    assert!(has("Downloads/movie.mp4", Rule::Download), "{got:?}");
    assert!(has("Downloads/a.iso.part", Rule::PartialDownload), "{got:?}");
    for a in &m.candidates {
        for b in &m.candidates {
            if a.path != b.path {
                assert!(!a.path.starts_with(&b.path), "{:?} inside {:?}", a.path, b.path);
            }
        }
    }
    assert!(m.candidates.windows(2).all(|w| w[0].size >= w[1].size));
    let nm = m.candidates.iter().find(|c| c.path.ends_with("web/node_modules")).unwrap();
    let du = Command::new("/usr/bin/du").arg("-sk").arg(&nm.path).output().unwrap();
    let k: u64 = String::from_utf8(du.stdout).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert_eq!(nm.size.div_ceil(1024), k, "a candidate folder's size is its whole size");
}

#[test]
fn small_candidates_are_not_listed_but_still_counted() {
    let t = Tmp::new();
    write(&t.0.join("Downloads/tiny.txt"), 100);
    let m = run(&t.0, &opts());
    assert!(m.candidates.is_empty());
    assert!(m.root.cand > 0, "the bytes still count as removable");
}

#[test]
fn unreadable_folder_is_reported_not_hidden() {
    let t = Tmp::new();
    write(&t.0.join("open/a"), 5000);
    write(&t.0.join("locked/secret"), 5000);
    fs::set_permissions(t.0.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(t.0.join("locked")).is_ok() {
        eprintln!("running as a user who can read mode-000 folders; skipping");
        return;
    }
    let m = run(&t.0, &opts());
    let p = m.problems.iter().find(|p| p.path.ends_with("locked")).expect("locked listed");
    assert_eq!(p.kind, ProblemKind::ReadDir);
    assert_eq!(p.errno, 13, "EACCES");
}

#[test]
fn skip_list_and_root_errors() {
    let t = Tmp::new();
    write(&t.0.join("Library/CloudStorage/x"), 50_000);
    write(&t.0.join("keep/y"), 50_000);
    let mut o = opts();
    o.skip = vec![t.0.join("Library/CloudStorage")];
    let m = run(&t.0, &o);
    assert_eq!(m.skipped_by_rule, vec![t.0.join("Library/CloudStorage")]);
    let cancel = AtomicBool::new(false);
    let r = Rules::for_home(&t.0);
    assert!(matches!(measure(&t.0.join("nope"), &r, &o, &cancel, &mut |_| {}), Err(WalkError::Root(_))));
    assert!(matches!(measure(&t.0.join("keep/y"), &r, &o, &cancel, &mut |_| {}), Err(WalkError::Root(_))));
}

#[test]
fn cancel_and_progress() {
    let t = Tmp::new();
    for i in 0..20 {
        write(&t.0.join(format!("d{i}/f")), 100);
    }
    let r = Rules::for_home(&t.0);
    let cancel = AtomicBool::new(true);
    assert!(matches!(measure(&t.0, &r, &opts(), &cancel, &mut |_| {}), Err(WalkError::Cancelled)));
    let cancel = AtomicBool::new(false);
    let mut calls = 0;
    let mut last_dirs = 0;
    let m = measure(&t.0, &r, &opts(), &cancel, &mut |p| {
        calls += 1;
        last_dirs = p.dirs;
    })
    .unwrap();
    assert!(calls >= 2);
    assert_eq!(last_dirs, m.dirs, "the final report has the final counts");
    assert_eq!(m.dirs, 21);
    assert_eq!(m.files, 20);
}

#[test]
fn deep_tree_does_not_overflow_the_stack() {
    let t = Tmp::new();
    let mut p = t.0.clone();
    for _ in 0..200 {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    write(&p.join("leaf"), 10);
    let m = run(&t.0, &opts());
    assert_eq!(m.dirs, 201);
    assert_eq!(m.root.size.div_ceil(1024), du_k(&t.0));
}

/// With no depth limit, a big file 8 levels down gets its own node and every
/// level still adds up; with a limit of 4 it is folded into level 4.
#[test]
fn no_depth_limit_keeps_deep_big_items() {
    let t = Tmp::new();
    let deep = t.0.join("a/b/c/d/e/f/g/h");
    write(&deep.join("big.bin"), 2 << 20);
    write(&t.0.join("a/b/c/small"), 10_000);
    let mut o = opts();
    o.max_depth = None;
    let m = run(&t.0, &o);
    check_sums(&m.root);
    let mut n = &m.root;
    for name in ["a", "b", "c", "d", "e", "f", "g", "h", "big.bin"] {
        n = n.children.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} kept"));
    }
    assert_eq!(n.kind, NodeKind::File);
    assert_eq!(n.size, blocks(&deep.join("big.bin")));
    let c = &m.root.children[0].children[0].children[0];
    assert!(c.children.iter().any(|k| k.kind == NodeKind::Rest), "c's small file and own blocks are its Rest");

    o.max_depth = Some(4);
    let m4 = run(&t.0, &o);
    check_sums(&m4.root);
    let d = &m4.root.children[0].children[0].children[0].children[0];
    assert_eq!(d.name, "d");
    assert!(d.children.is_empty(), "level 4 keeps no children");
    assert_eq!(m4.root.size, m.root.size, "the limit changes the tree, not the sizes");
}

/// APFS refuses names that are not valid UTF-8. If this filesystem accepts them,
/// the walk must carry the raw bytes through.
#[test]
fn non_utf8_names() {
    let t = Tmp::new();
    let name = OsStr::from_bytes(b"bad\xffname");
    match File::create(t.0.join(name)) {
        Err(e) => eprintln!("filesystem refuses non-UTF-8 names ({e}); skipping"),
        Ok(mut f) => {
            f.write_all(&vec![1u8; 2 << 20]).unwrap();
            drop(f);
            let m = run(&t.0, &opts());
            assert!(m.root.children.iter().any(|c| c.name.as_bytes() == b"bad\xffname"));
        }
    }
}
