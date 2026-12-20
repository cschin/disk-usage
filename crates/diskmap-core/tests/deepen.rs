//! "Measure deeper here": a folder measured again with a smaller cut is grafted
//! into a copy of the snapshot. Known answers come from a direct walk.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use diskmap_core::actions::{self, Act, Msg};
use diskmap_core::handler::{handle, Req};
use diskmap_core::model::Model;
use diskmap_core::render::Mode;
use diskmap_core::rules::Rules;
use diskmap_core::snapshot::{deepen, from_measure, SNode, Snapshot, Volume};
use diskmap_core::walk::{measure, NodeKind, Options};

static N: AtomicUsize = AtomicUsize::new(0);
const CUT: u64 = 256 << 10;

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir()
            .join(format!("diskmap-deepen-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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

fn opts(min_node: u64) -> Options {
    Options {
        max_depth: None,
        min_node,
        min_candidate: 64 << 10,
        one_device: true,
        skip: vec![],
        progress_every: Duration::from_millis(0),
    }
}

fn snap(home: &Path, min_node: u64) -> Snapshot {
    let o = opts(min_node);
    let cancel = AtomicBool::new(false);
    let m = measure(home, &Rules::for_home(home), &o, &cancel, &mut |_| {}).unwrap();
    from_measure(home, &o, &m, 0, 0, Volume { total: 1 << 40, free: 1 << 39 }, Duration::ZERO)
}

fn check_sums(n: &SNode) {
    if !n.children.is_empty() {
        assert_eq!(n.children.iter().map(|c| c.size).sum::<u64>(), n.size, "children of {} sum to it", n.name);
    }
    n.children.iter().for_each(check_sums);
}

fn child<'a>(n: &'a SNode, name: &str) -> &'a SNode {
    n.children.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} in {}", n.name))
}

/// home: big/ (f.bin 2 MB, sub1/ 3 x 400 KB, node_modules/ 2 x 700 KB) and other.bin 5 MB.
/// With a 4 MiB cut, big is a leaf; measured deeper with 256 KiB, its contents appear.
fn build(t: &Path) {
    write(&t.join("big/f.bin"), 2_000_000);
    for i in 0..3 {
        write(&t.join(format!("big/sub1/s{i}")), 400_000);
    }
    for i in 0..2 {
        write(&t.join(format!("big/node_modules/m{i}")), 700_000);
    }
    write(&t.join("other.bin"), 5_000_000);
}

#[test]
fn deeper_graft_equals_a_direct_walk_and_sizes_still_add_up() {
    let t = Tmp::new();
    build(&t.0);
    let big = t.0.join("big");
    let s1 = snap(&t.0, 4 << 20);
    assert!(child(&s1.home, "big").children.is_empty(), "big is a leaf at the 4 MiB cut");
    // the disk changes after the first measure
    write(&big.join("sub1/new.bin"), 500_000);

    let cancel = AtomicBool::new(false);
    let s2 = deepen(&s1, &big, CUT, &cancel, &mut |_| {}).unwrap();

    // the grafted subtree equals a direct walk of big with the same cut
    let direct = snap(&big, CUT);
    let mut g = child(&s2.home, "big").clone();
    assert_eq!(g.deeper.map(|d| d.min_node), Some(CUT));
    g.deeper = None;
    g.name = direct.home.name.clone();
    assert_eq!(g, direct.home);
    for name in ["f.bin", "sub1", "node_modules"] {
        child(&g, name);
    }
    assert_eq!(child(&g, "sub1").children.iter().filter(|c| c.node == NodeKind::File).count(), 4);

    // ancestors carry the change: the total equals a fresh full walk, and sums hold
    check_sums(&s2.home);
    assert_eq!(s2.home.size, snap(&t.0, 4 << 20).home.size);
    assert!(s2.home.size > s1.home.size);
    assert_eq!(child(&s2.home, "other.bin"), child(&s1.home, "other.bin"), "siblings untouched");

    // candidates inside are replaced, not doubled
    let nm: Vec<_> = s2.candidates.iter().filter(|c| c.path_buf() == big.join("node_modules")).collect();
    assert_eq!(nm.len(), 1, "{:?}", s2.candidates);
    assert_eq!(s1.candidates.len(), s2.candidates.len());

    // new generation: old ids are stale, the folder resolves in the new model
    assert_ne!(s1.generation, s2.generation);
    let m1 = Model::new(s1.clone());
    let m2 = Model::new(s2.clone());
    let old = format!("snap={}", m1.generation());
    let get = |m: &Model, path: &str, q: &str| handle(Some(m), Mode::App, &Req { method: "GET", path, query: q });
    assert_eq!(get(&m2, "/view/n1", &old).status, 409, "an id of the old snapshot is refused");
    let i = m2.find_dir(&big).expect("big in the new model");
    assert_eq!(m2.target(&format!("n{i}")).unwrap().path, big);
    assert!(m2.nodes[m2.view_of(i)].zoomable());
    let q = format!("snap={}&view=n{}", m2.generation(), m2.view_of(i));
    let page = String::from_utf8(get(&m2, "/", &q).body).unwrap();
    assert!(page.contains(&format!("data-view=\"n{}\"", m2.view_of(i))), "the page reopens at the folder");
    let stale = format!("snap=old&view=n{i}");
    assert!(String::from_utf8(get(&m2, "/", &stale).body).unwrap().contains("data-view=\"n0\""), "stale view ignored");
    assert!(page.contains("measured deeper"), "the folder says it was measured deeper");

    // saved as version 2 and read back the same
    let f = t.0.join("s2.json");
    s2.save(&f).unwrap();
    assert_eq!(Snapshot::load(&f).unwrap(), s2);
}

#[test]
fn deeper_requests_are_checked() {
    let t = Tmp::new();
    build(&t.0);
    let big = t.0.join("big");
    let s = snap(&t.0, 4 << 20);
    let m = Model::new(s.clone());
    let g = m.generation().to_owned();
    let id = |name: &str| format!("n{}", m.nodes.iter().position(|n| n.name == name).unwrap());
    let msg = |id: &str, snap: &str| Msg { act: Act::MeasureDeeper, id: id.into(), snap: snap.into(), detail: String::new() };

    assert_eq!(actions::deeper_target(&m, &msg(&id("big"), &g), &t.0), Ok(big.clone()));
    assert!(actions::deeper_target(&m, &msg(&id("big"), "stale"), &t.0).is_err(), "stale snapshot");
    assert!(actions::deeper_target(&m, &msg(&id("other.bin"), &g), &t.0).is_err(), "a file");
    // the snapshot's own home_dir is not trusted: the real home must contain the folder
    let other_home = std::env::temp_dir().join("diskmap-not-this-home");
    assert!(actions::deeper_target(&m, &msg(&id("big"), &g), &other_home).is_err(), "outside the real home");
    assert!(actions::deeper_target(&m, &msg(&id("big"), &g), Path::new("rel")).is_err(), "a relative home");
    assert!(actions::deeper_target(&m, &msg("n0", &g), &t.0).is_err(), "the synthetic root");
    assert!(actions::deeper_target(&m, &msg("c0", &g), &t.0).is_err(), "candidate ids are not tree folders");
    assert!(actions::deeper_target(&m, &msg("/etc", &g), &t.0).is_err(), "a path is not an id");
    assert!(actions::parse(r#"{"act":"measure_deeper","id":"n1","snap":"x"}"#).is_ok());

    let cancel = AtomicBool::new(false);
    assert!(deepen(&s, Path::new("/tmp"), CUT, &cancel, &mut |_| {}).is_err(), "outside the home folder");
    assert!(deepen(&s, &t.0.join("other.bin"), CUT, &cancel, &mut |_| {}).is_err(), "a file");
    assert!(deepen(&s, &t.0.join("big/../big"), CUT, &cancel, &mut |_| {}).is_err(), "not a plain path");
    assert!(deepen(&s, &big.join("sub1"), CUT, &cancel, &mut |_| {}).is_err(), "not in the snapshot's tree");
    let cancelled = AtomicBool::new(true);
    fs::create_dir_all(big.join("sub1/inner")).unwrap();
    assert_eq!(deepen(&s, &big, CUT, &cancelled, &mut |_| {}).unwrap_err(), "Cancelled");

    // the folder replaced by a symlink since the measure: refused
    fs::rename(&big, t.0.join("moved")).unwrap();
    std::os::unix::fs::symlink(t.0.join("moved"), &big).unwrap();
    assert!(actions::deeper_target(&m, &msg(&id("big"), &g), &t.0).is_err(), "a symlink now");
}
