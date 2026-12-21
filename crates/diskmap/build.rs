//! Embed the git revision (commit count) and hash, for the window title, the
//! About panel and `diskmap --version`. Outside a git checkout both are "unknown".

use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let rev = git(&root, &["rev-list", "--count", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let mut hash = git(&root, &["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".into());
    // Tracked files changed since the commit: say so, so a build is never mistaken for the commit.
    if git(&root, &["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty()) {
        hash.push_str("+changes");
    }
    println!("cargo:rustc-env=DISKMAP_GIT_REV={rev}");
    println!("cargo:rustc-env=DISKMAP_GIT_HASH={hash}");
    // Re-run when HEAD moves or the index changes (a commit, a checkout, a stage).
    // The sources too, so an edit since the commit shows as "+changes".
    for p in [".git/HEAD", ".git/index", ".git/refs/heads", "crates", "Cargo.toml", "Cargo.lock"] {
        let f = root.join(p);
        if f.exists() {
            println!("cargo:rerun-if-changed={}", f.display());
        }
    }
}
