//! The in-memory model of one snapshot: a node table, the id table for
//! actions, every zoomable view laid out, and the rendered views.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::layout::{squarify, Rect};
use crate::rules::Rule;
use crate::snapshot::{Deeper, SNode, Snapshot};
use crate::walk::NodeKind;

/// The reference box every view is laid out in (the old page's `#map`).
pub const BOX: Rect = Rect { x: 0.0, y: 0.0, w: 1200.0, h: 560.0 };
/// Grandchildren are drawn inside a tile at least this big (reference px).
pub const NEST_MIN: (f64, f64) = (120.0, 80.0);
/// Palette size for top-level colour groups.
pub const GROUPS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct MNode {
    pub name: String,
    pub size: u64,
    pub cand: u64,
    pub mtime: i64,
    pub rule: Option<Rule>,
    pub kind: NodeKind,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
    /// What actions act on; `None` for synthetic nodes.
    pub target: Option<Target>,
    pub group: usize,
    /// Set when this folder was measured again with a smaller cut.
    pub deeper: Option<Deeper>,
}

impl MNode {
    pub fn zoomable(&self) -> bool {
        !self.children.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Model {
    pub snap: Snapshot,
    pub nodes: Vec<MNode>,
    /// Position of each node in its parent's view, in reference px.
    pub tile: HashMap<usize, Rect>,
    /// Position of a grandchild inside the tile it is drawn in (the host),
    /// in that tile's px: `(host, rect)`. With chains collapsed, the host is
    /// the head of the chain and the grandchild a child of its end.
    pub nested: HashMap<usize, (usize, Rect)>,
    /// For a folder that holds one subfolder and only a small rest, that
    /// subfolder: the chain is shown as one tile and one view.
    pub next: Vec<Option<usize>>,
}

pub const ROOT: usize = 0;

impl Model {
    pub fn new(snap: Snapshot) -> Model {
        let mut m = Model { nodes: Vec::new(), tile: HashMap::new(), nested: HashMap::new(), next: Vec::new(), snap };
        let used = m.snap.volume.total.saturating_sub(m.snap.volume.free);
        let home = m.snap.home.clone();
        let home_path = m.snap.home_path();
        let (apps, brew) = (m.snap.applications, m.snap.homebrew);
        let other = used.saturating_sub(home.size + apps + brew);

        m.push(MNode {
            name: "Used space".into(),
            size: 0,
            cand: 0,
            mtime: 0,
            rule: None,
            kind: NodeKind::Dir,
            children: vec![],
            parent: None,
            target: None,
            group: 0,
            deeper: None,
        });
        // The home folder's own children become top-level tiles, as on the old page.
        if home.children.is_empty() {
            m.add(&home, ROOT, home_path.clone(), Some(home_path.clone()));
        } else {
            for c in &home.children {
                let id = m.add(c, ROOT, home_path.join(c.name_os()), Some(home_path.clone()));
                if c.node == NodeKind::Rest {
                    m.nodes[id].name = "Other files in ~".into();
                }
            }
        }
        for (name, size, path) in [("Applications", apps, Some("/Applications")), ("Homebrew", brew, Some("/opt/homebrew")), ("macOS and other volumes", other, None)] {
            if size > 0 {
                m.push(MNode {
                    name: name.into(),
                    size,
                    cand: 0,
                    mtime: 0,
                    rule: None,
                    kind: if path.is_some() { NodeKind::Dir } else { NodeKind::Rest },
                    children: vec![],
                    parent: Some(ROOT),
                    target: path.map(|p| Target { path: p.into(), is_dir: true }),
                    group: 0,
                    deeper: None,
                });
                let id = m.nodes.len() - 1;
                m.nodes[ROOT].children.push(id);
            }
        }
        let kids = m.nodes[ROOT].children.clone();
        m.nodes[ROOT].size = kids.iter().map(|&k| m.nodes[k].size).sum();
        m.nodes[ROOT].cand = kids.iter().map(|&k| m.nodes[k].cand).sum();
        let mut order = std::mem::take(&mut m.nodes[ROOT].children);
        order.sort_by(|&a, &b| m.nodes[b].size.cmp(&m.nodes[a].size));
        m.nodes[ROOT].children = order.clone();
        for (i, &k) in order.iter().enumerate() {
            m.set_group(k, i % GROUPS);
        }
        m.next = (0..m.nodes.len()).map(|i| m.merges(i)).collect();
        m.lay_out();
        m
    }

    /// The one subfolder `id` collapses into, if `id` is a folder holding one
    /// subfolder and otherwise only a rest under the size cut.
    fn merges(&self, id: usize) -> Option<usize> {
        let n = &self.nodes[id];
        if id == ROOT || n.kind != NodeKind::Dir {
            return None;
        }
        let mut dir = None;
        for &c in &n.children {
            match self.nodes[c].kind {
                NodeKind::Dir if dir.is_none() => dir = Some(c),
                NodeKind::Rest if self.nodes[c].size < self.snap.options.min_node => {}
                _ => return None,
            }
        }
        dir
    }

    /// The view shown for `id`: the end of its collapsed chain.
    pub fn view_of(&self, mut id: usize) -> usize {
        while let Some(n) = self.next[id] {
            id = n;
        }
        id
    }

    /// Where Esc goes from `view`: the nearest ancestor that has a view of its own.
    pub fn up(&self, view: usize) -> Option<usize> {
        let mut p = self.nodes[view].parent?;
        while self.next[p].is_some() {
            p = self.nodes[p].parent?;
        }
        Some(p)
    }

    /// A tile's label: the names along its collapsed chain, joined by `/`.
    pub fn label(&self, id: usize) -> String {
        let mut s = self.nodes[id].name.clone();
        let mut i = id;
        while let Some(n) = self.next[i] {
            s.push('/');
            s.push_str(&self.nodes[n].name);
            i = n;
        }
        s
    }

    fn push(&mut self, n: MNode) {
        self.nodes.push(n);
    }

    /// Add a snapshot node under `parent`. `path` is its own path; `parent_dir` the folder a Rest acts on.
    fn add(&mut self, s: &SNode, parent: usize, path: PathBuf, parent_dir: Option<PathBuf>) -> usize {
        let id = self.nodes.len();
        let target = match s.node {
            NodeKind::Rest => parent_dir.map(|p| Target { path: p, is_dir: true }),
            NodeKind::Dir => Some(Target { path: path.clone(), is_dir: true }),
            NodeKind::File => Some(Target { path: path.clone(), is_dir: false }),
        };
        self.nodes.push(MNode {
            name: s.name.clone(),
            size: s.size,
            cand: s.cand,
            mtime: s.mtime,
            rule: s.kind,
            kind: s.node,
            children: vec![],
            parent: Some(parent),
            target,
            group: 0,
            deeper: s.deeper,
        });
        self.nodes[parent].children.push(id);
        for c in &s.children {
            self.add(c, id, path.join(c.name_os()), Some(path.clone()));
        }
        // largest first for squarify; Rest stays among them by size
        let mut kids = std::mem::take(&mut self.nodes[id].children);
        kids.sort_by(|&a, &b| self.nodes[b].size.cmp(&self.nodes[a].size));
        self.nodes[id].children = kids;
        id
    }

    fn set_group(&mut self, id: usize, g: usize) {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            self.nodes[n].group = g;
            stack.extend(self.nodes[n].children.iter().copied());
        }
    }

    fn lay_out(&mut self) {
        for v in 0..self.nodes.len() {
            // a folder inside a collapsed chain has no view of its own
            if !self.nodes[v].zoomable() || self.next[v].is_some() {
                continue;
            }
            let kids = self.nodes[v].children.clone();
            let sizes: Vec<u64> = kids.iter().map(|&k| self.nodes[k].size).collect();
            for (i, r) in squarify(&sizes, BOX) {
                let k = kids[i];
                self.tile.insert(k, r);
                let end = self.view_of(k);
                if self.nodes[end].zoomable() && r.w > NEST_MIN.0 && r.h > NEST_MIN.1 {
                    let gk = self.nodes[end].children.clone();
                    let gs: Vec<u64> = gk.iter().map(|&g| self.nodes[g].size).collect();
                    for (j, q) in squarify(&gs, Rect::new(3.0, 40.0, r.w - 6.0, r.h - 43.0)) {
                        self.nested.insert(gk[j], (k, q));
                    }
                }
            }
        }
    }

    pub fn generation(&self) -> &str {
        &self.snap.generation
    }

    /// `n<index>` for a tree node, `c<index>` for a candidate.
    pub fn parse_id(&self, id: &str) -> Option<Id> {
        let (tag, num) = id.split_at_checked(1)?;
        if num.is_empty() || num.len() > 9 || !num.bytes().all(|b| b.is_ascii_digit()) || (num.len() > 1 && num.starts_with('0')) {
            return None;
        }
        let i: usize = num.parse().ok()?;
        match tag {
            "n" if i < self.nodes.len() => Some(Id::Node(i)),
            "c" if i < self.snap.candidates.len() => Some(Id::Cand(i)),
            _ => None,
        }
    }

    /// What an action on `id` acts on.
    pub fn target(&self, id: &str) -> Option<Target> {
        match self.parse_id(id)? {
            Id::Node(i) => self.nodes[i].target.clone(),
            Id::Cand(i) => {
                let c = &self.snap.candidates[i];
                Some(Target { path: c.path_buf(), is_dir: c.is_dir })
            }
        }
    }

    /// The chain from the root to `id`.
    pub fn chain(&self, id: usize) -> Vec<usize> {
        let mut v = vec![id];
        while let Some(p) = self.nodes[*v.last().unwrap()].parent {
            v.push(p);
        }
        v.reverse();
        v
    }

    /// The folder node at `path`, if the tree has one.
    pub fn find_dir(&self, path: &Path) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n.kind == NodeKind::Dir && n.target.as_ref().is_some_and(|t| t.is_dir && t.path == path))
    }

    /// A folder in the home folder that can be measured again on its own.
    pub fn can_deepen(&self, id: usize) -> bool {
        let n = &self.nodes[id];
        n.kind == NodeKind::Dir && n.target.as_ref().is_some_and(|t| t.is_dir && t.path.starts_with(self.home()))
    }

    pub fn candidate_total(&self) -> u64 {
        self.snap.candidates.iter().map(|c| c.size).sum()
    }

    pub fn home(&self) -> PathBuf {
        self.snap.home_path()
    }

    /// Shorten a path under the home folder to `~/...` for display.
    pub fn display_path(&self, p: &Path) -> String {
        match p.strip_prefix(self.home()) {
            Ok(r) if r.as_os_str().is_empty() => "~".into(),
            Ok(r) => format!("~/{}", r.to_string_lossy()),
            Err(_) => p.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Node(usize),
    Cand(usize),
}
