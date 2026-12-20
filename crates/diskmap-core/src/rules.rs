//! Cleanup-candidate rules, ported from `archive/python/measure_tree.py`.
//! Pure functions of a path (and a folder's entry names, or a file's size).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::GIB;

/// Why something can usually be removed or made again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    Models,
    CargoTarget,
    #[serde(rename = "cachedir-tag")]
    CacheDirTag,
    Cache,
    Download,
    GitPack,
    PartialDownload,
    VmImage,
}

impl Rule {
    /// Stable machine name, used in the snapshot.
    pub fn code(self) -> &'static str {
        match self {
            Rule::Models => "models",
            Rule::CargoTarget => "cargo-target",
            Rule::CacheDirTag => "cachedir-tag",
            Rule::Cache => "cache",
            Rule::Download => "download",
            Rule::GitPack => "git-pack",
            Rule::PartialDownload => "partial-download",
            Rule::VmImage => "vm-image",
        }
    }

    /// Text shown on the page (same wording as the Python version).
    pub fn label(self) -> &'static str {
        match self {
            Rule::Models => "downloaded models",
            Rule::CargoTarget => "build output (cargo clean)",
            Rule::CacheDirTag => "build output or cache (CACHEDIR.TAG)",
            Rule::Cache => "cache",
            Rule::Download => "download",
            Rule::GitPack => "unfinished git pack",
            Rule::PartialDownload => "unfinished download",
            Rule::VmImage => "virtual-machine disk image",
        }
    }
}

const CACHE_NAMES: [&str; 10] = [
    "__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", "node_modules", ".gradle", ".next",
    ".parcel-cache", ".tox", ".nox",
];
/// `.raw` only as `Docker.raw`: other `.raw` files are data.
const VM_SUFFIXES: [&str; 5] = [".img", ".qcow2", ".vmdk", ".vdi", ".sparseimage"];

/// The rules, bound to one home folder.
#[derive(Clone, Debug)]
pub struct Rules {
    model_dirs: Vec<PathBuf>,
    cache_parents: Vec<PathBuf>,
    downloads: PathBuf,
}

impl Rules {
    pub fn for_home(home: &Path) -> Self {
        Rules {
            model_dirs: [".ollama", ".cache/huggingface", ".lmstudio", ".cache/lm-studio"]
                .iter()
                .map(|p| home.join(p))
                .collect(),
            cache_parents: vec![home.join(".cache"), home.join("Library/Caches")],
            downloads: home.join("Downloads"),
        }
    }

    /// A folder, given the names of its entries.
    pub fn classify_dir(&self, path: &Path, names: &HashSet<OsString>) -> Option<Rule> {
        if self.model_dirs.iter().any(|m| m == path) {
            return Some(Rule::Models);
        }
        let name = path.file_name().unwrap_or_default();
        if name == "target" && (names.contains(OsStr::new("debug")) || names.contains(OsStr::new("release"))) {
            return Some(Rule::CargoTarget);
        }
        if names.contains(OsStr::new("CACHEDIR.TAG")) {
            return Some(Rule::CacheDirTag);
        }
        if CACHE_NAMES.iter().any(|c| name == *c) {
            return Some(Rule::Cache);
        }
        let parent = path.parent();
        if parent.is_some_and(|p| self.cache_parents.iter().any(|c| c == p)) {
            return Some(Rule::Cache);
        }
        if parent == Some(self.downloads.as_path()) {
            return Some(Rule::Download);
        }
        None
    }

    /// A file (anything not a folder), given its allocated size.
    pub fn classify_file(&self, path: &Path, size: u64) -> Option<Rule> {
        let name = path.file_name().unwrap_or_default().as_bytes();
        let parent = path.parent();
        if name.starts_with(b"tmp_pack_") && parent.is_some_and(|p| p.ends_with(".git/objects/pack")) {
            return Some(Rule::GitPack);
        }
        if is_partial(name) {
            return Some(Rule::PartialDownload);
        }
        if size >= GIB && (VM_SUFFIXES.iter().any(|s| name.ends_with(s.as_bytes())) || name == b"Docker.raw") {
            return Some(Rule::VmImage);
        }
        if parent == Some(self.downloads.as_path()) {
            return Some(Rule::Download);
        }
        None
    }
}

/// `(\.part(\.\d+)?|\.crdownload|\.download|\.partial)$`
fn is_partial(name: &[u8]) -> bool {
    if [&b".part"[..], b".crdownload", b".download", b".partial"].iter().any(|s| name.ends_with(s)) {
        return true;
    }
    let digits = name.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && name[..name.len() - digits].ends_with(b".part.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r() -> Rules {
        Rules::for_home(Path::new("/Users/u"))
    }
    fn names(n: &[&str]) -> HashSet<OsString> {
        n.iter().map(OsString::from).collect()
    }
    fn d(p: &str, n: &[&str]) -> Option<Rule> {
        r().classify_dir(Path::new(p), &names(n))
    }
    fn f(p: &str, size: u64) -> Option<Rule> {
        r().classify_file(Path::new(p), size)
    }

    #[test]
    fn folders() {
        assert_eq!(d("/Users/u/.ollama", &[]), Some(Rule::Models));
        assert_eq!(d("/Users/u/.cache/huggingface", &[]), Some(Rule::Models));
        assert_eq!(d("/Users/u/x/.ollama", &[]), None, "model stores only at their home path");
        assert_eq!(d("/Users/u/p/target", &["debug"]), Some(Rule::CargoTarget));
        assert_eq!(d("/Users/u/p/target", &["release", "x"]), Some(Rule::CargoTarget));
        assert_eq!(d("/Users/u/p/target", &["classes"]), None, "a target/ without debug or release");
        assert_eq!(d("/Users/u/p/build", &["CACHEDIR.TAG"]), Some(Rule::CacheDirTag));
        assert_eq!(d("/Users/u/p/node_modules", &[]), Some(Rule::Cache));
        assert_eq!(d("/Users/u/p/__pycache__", &[]), Some(Rule::Cache));
        assert_eq!(d("/Users/u/.cache/pip", &[]), Some(Rule::Cache));
        assert_eq!(d("/Users/u/Library/Caches/com.x", &[]), Some(Rule::Cache));
        assert_eq!(d("/Users/u/.cache", &[]), None, "the cache parent itself is not a candidate");
        assert_eq!(d("/Users/u/Downloads/stuff", &[]), Some(Rule::Download));
        assert_eq!(d("/Users/u/Downloads/stuff/deeper", &[]), None);
        assert_eq!(d("/Users/u/Documents", &[]), None);
    }

    #[test]
    fn files() {
        assert_eq!(f("/Users/u/r/.git/objects/pack/tmp_pack_abc", 1), Some(Rule::GitPack));
        assert_eq!(f("/Users/u/r/objects/pack/tmp_pack_abc", 1), None);
        assert_eq!(f("/Users/u/a.iso.part", 1), Some(Rule::PartialDownload));
        assert_eq!(f("/Users/u/a.iso.part.3", 1), Some(Rule::PartialDownload));
        assert_eq!(f("/Users/u/a.iso.part.", 1), None);
        assert_eq!(f("/Users/u/a.party", 1), None);
        assert_eq!(f("/Users/u/a.crdownload", 1), Some(Rule::PartialDownload));
        assert_eq!(f("/Users/u/a.download", 1), Some(Rule::PartialDownload));
        assert_eq!(f("/Users/u/a.partial", 1), Some(Rule::PartialDownload));
        assert_eq!(f("/Users/u/vm/disk.qcow2", GIB), Some(Rule::VmImage));
        assert_eq!(f("/Users/u/vm/disk.qcow2", GIB - 1), None, "VM images only from 1 GiB");
        assert_eq!(f("/Users/u/vm/Docker.raw", 2 * GIB), Some(Rule::VmImage));
        assert_eq!(f("/Users/u/vm/scan.raw", 2 * GIB), None);
        assert_eq!(f("/Users/u/Downloads/a.pdf", 1), Some(Rule::Download));
        assert_eq!(f("/Users/u/Downloads/x/a.pdf", 1), None);
    }
}
