//! Actions the page can ask for. The page sends an id and the snapshot
//! generation, never a path; Rust looks the path up and checks it.
//! This module only plans; the binary runs the plan.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use serde::Deserialize;

use crate::model::Model;

pub const MAX_MSG: usize = 4096;

/// Terminal apps a folder may be opened in, by bundle id.
pub const TERMINALS: [&str; 3] = ["com.apple.Terminal", "com.googlecode.iterm2", "com.cmuxterm.app"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Terminal,
    Finder,
    CopyPath,
    CopyCd,
    CspViolation,
    /// A script error on the page: logged, never acted on.
    JsError,
    /// Measure one folder again with a smaller cut (the app runs it).
    MeasureDeeper,
    // app commands, no id
    Measure,
    Cancel,
    RevealSnapshots,
    OpenFda,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Msg {
    pub act: Act,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub snap: String,
    #[serde(default)]
    pub detail: String,
}

pub fn parse(raw: &str) -> Result<Msg, String> {
    if raw.len() > MAX_MSG {
        return Err("message too long".into());
    }
    serde_json::from_str(raw).map_err(|e| format!("bad message: {e}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Run `/usr/bin/open` with these arguments (no shell).
    Open(Vec<OsString>),
    /// Put these bytes on the clipboard.
    Copy(Vec<u8>),
}

pub const OPEN: &str = "/usr/bin/open";

/// Quote for zsh/sh: single quotes, `'` becomes `'\''`.
pub fn sh_quote(p: &Path) -> Vec<u8> {
    let mut v = vec![b'\''];
    for &b in p.as_os_str().as_bytes() {
        if b == b'\'' {
            v.extend_from_slice(b"'\\''");
        } else {
            v.push(b);
        }
    }
    v.push(b'\'');
    v
}

/// True if the bytes hold a control character (below 0x20, or 0x7F). Pasted into
/// a shell, a newline runs what follows it and ESC can trigger key bindings,
/// even inside quotes, so such a path is never put on the clipboard.
pub fn has_control(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| b < 0x20 || b == 0x7f)
}

/// Refuse a path if any folder on the way to it is now a symlink, or the path
/// no longer resolves to itself. Paths in a snapshot are real paths: the walk
/// starts at a canonical root and never follows symlinks. So a path whose
/// `realpath` differs had a parent swapped for a symlink (or similar) since the
/// measure, and an action would land somewhere else.
pub fn still_real(path: &Path) -> Result<(), String> {
    match std::fs::canonicalize(path) {
        Ok(real) if real == path => Ok(()),
        Ok(_) => Err("refused: a folder on the way to it is now a link to somewhere else; measure again".into()),
        Err(_) => Err("it no longer exists".into()),
    }
}

/// Name extensions a terminal app (or LaunchServices for it) may treat as a
/// document to run or an app to launch, even for a folder. A folder with such
/// a name is never handed to a terminal; Copy cd still works for it.
/// Tried by hand (macOS 27.3): Terminal given an empty `x.command` folder ran
/// nothing and opened no window, so refusing with a message is also the
/// clearer behaviour, not only the safer one.
pub const TERMINAL_UNSAFE_EXT: [&str; 26] = [
    "app", "command", "tool", "terminal", "sh", "bash", "zsh", "csh", "tcsh", "ksh", "fish", "py", "pl", "rb",
    "scpt", "scptd", "applescript", "workflow", "action", "bundle", "plugin", "framework", "pkg", "mpkg",
    "appex", "xpc",
];

/// True if the folder's own name ends in an extension from
/// [`TERMINAL_UNSAFE_EXT`] (case-insensitive). A leading dot alone (`.cache`)
/// is not an extension.
pub fn terminal_unsafe_name(folder: &Path) -> bool {
    let Some(name) = folder.file_name() else { return false };
    let b = name.as_bytes();
    let Some(dot) = b.iter().rposition(|&c| c == b'.') else { return false };
    if dot == 0 {
        return false;
    }
    let ext = String::from_utf8_lossy(&b[dot + 1..]).to_ascii_lowercase();
    TERMINAL_UNSAFE_EXT.contains(&ext.as_str())
}

/// Check a request to measure a folder deeper: a current id of a tree folder
/// in the home folder that is still a real folder (not a symlink). `home` is the
/// real home folder ($HOME), not the one the snapshot file claims.
pub fn deeper_target(m: &Model, msg: &Msg, home: &Path) -> Result<std::path::PathBuf, String> {
    if msg.snap != m.generation() {
        return Err("the snapshot changed: reload".into());
    }
    let Some(crate::model::Id::Node(i)) = m.parse_id(&msg.id) else { return Err("unknown item".into()) };
    if !m.can_deepen(i) {
        return Err("only folders in the home folder can be measured deeper".into());
    }
    let path = m.nodes[i].target.as_ref().ok_or("unknown item")?.path.clone();
    if !path.is_absolute() || path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err("refused: not a plain absolute path".into());
    }
    if !home.is_absolute() || !path.starts_with(home) {
        return Err("only folders in the home folder can be measured deeper".into());
    }
    let md = std::fs::symlink_metadata(&path).map_err(|_| "it no longer exists")?;
    if !md.is_dir() {
        return Err("it is no longer a folder".into());
    }
    still_real(&path)?;
    Ok(path)
}

/// Check an action on a node or candidate and say what to run.
pub fn plan(m: &Model, msg: &Msg, terminal: &str) -> Result<Plan, String> {
    if msg.snap != m.generation() {
        return Err("the snapshot changed: reload".into());
    }
    let t = m.target(&msg.id).ok_or("unknown item")?;
    let path = t.path;
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute() || bytes.contains(&0) || path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err("refused: not a plain absolute path".into());
    }
    let md = std::fs::symlink_metadata(&path).map_err(|_| "it no longer exists")?;
    if md.file_type().is_symlink() {
        return Err("refused: it is now a link to somewhere else; measure again".into());
    }
    still_real(&path)?;
    // A terminal is only ever given a folder: given a file, it may run it.
    let folder = if md.is_dir() { path.clone() } else { path.parent().ok_or("no parent folder")?.to_path_buf() };
    match msg.act {
        Act::Terminal => {
            if !TERMINALS.contains(&terminal) {
                return Err("terminal app not allowed".into());
            }
            if terminal_unsafe_name(&folder) {
                return Err("not opened: a terminal may treat a folder with this name as something to run; use Copy cd instead".into());
            }
            Ok(Plan::Open(vec!["-b".into(), terminal.into(), folder.into_os_string()]))
        }
        Act::Finder => Ok(Plan::Open(vec!["-R".into(), path.into_os_string()])),
        Act::CopyPath | Act::CopyCd if has_control(bytes) => {
            Err("not copied: the name holds a control character (such as a newline) that could run commands when pasted into a shell".into())
        }
        Act::CopyPath => Ok(Plan::Copy(bytes.to_vec())),
        Act::CopyCd => {
            let mut v = b"cd ".to_vec();
            v.extend(sh_quote(&folder));
            Ok(Plan::Copy(v))
        }
        _ => Err("not an item action".into()),
    }
}
