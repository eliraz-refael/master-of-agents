//! Every Claude conversation on disk: a transcript's folder and title from bounded reads of
//! its start and end, and a scanner over stores that rereads a transcript only when it changed.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use moa_core::UtcMs;
use moa_core::model::{FoundConversation, safe_id};
use serde_json::Value;

/// How much of a transcript's start `read_head` reads.
pub const HEAD_BYTES: u64 = 64 * 1024;
/// How much of a transcript's end `read_head` reads.
pub const TAIL_BYTES: u64 = 256 * 1024;
/// The most chars a title keeps, its `…` included.
pub const TITLE_CHARS: usize = 80;

/// What a transcript says about its conversation: the folder it ran in and its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub folder: PathBuf,
    pub title: String,
}

/// A transcript's folder and title, from at most `HEAD_BYTES` of its start and `TAIL_BYTES`
/// of its end. Only complete lines count: a partial line at either cut, a half-written last
/// line, and any line that isn't JSON are skipped. The folder is the first absolute `cwd`
/// in the head, else the last in the tail. `None` when neither has one, when the first line
/// that says `isSidechain` says true (a subagent's transcript), or when the path isn't a
/// readable regular file. The title is the last custom title, else the last AI title, else
/// the first real prompt, as one clean line of at most `TITLE_CHARS` chars (empty when
/// there is none).
pub fn read_head(path: &Path) -> Option<Head> {
    // Only a regular file: opening a FIFO would block.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let (head, tail) = if len <= HEAD_BYTES + TAIL_BYTES {
        (
            read_lines(&mut file, 0, HEAD_BYTES + TAIL_BYTES)?,
            Vec::new(),
        )
    } else {
        let head = read_lines(&mut file, 0, HEAD_BYTES)?;
        // One byte before the window too: a window that starts exactly on a line keeps it,
        // since the piece dropped is then just the end of the line before.
        let start = len - TAIL_BYTES - 1;
        let mut tail = read_lines(&mut file, start, TAIL_BYTES + 1)?;
        if !tail.is_empty() {
            tail.remove(0);
        }
        (head, tail)
    };
    let tail: Vec<Value> = tail.into_iter().filter_map(parse).collect();
    let head: Vec<Value> = head.into_iter().filter_map(parse).collect();

    // A subagent's transcript, which older Claude Code versions kept beside the
    // conversations: no conversation of its own.
    let sidechain = head
        .iter()
        .chain(&tail)
        .find_map(|v| v.get("isSidechain")?.as_bool());
    if sidechain == Some(true) {
        return None;
    }
    let folder = head
        .iter()
        .find_map(cwd)
        .or_else(|| tail.iter().rev().find_map(cwd))?;
    let all = || head.iter().chain(&tail);
    let title = all()
        .filter_map(|v| titled(v, "custom-title", "customTitle"))
        .next_back()
        .or_else(|| {
            all()
                .filter_map(|v| titled(v, "ai-title", "aiTitle"))
                .next_back()
        })
        .or_else(|| all().find_map(prompt))
        .unwrap_or_default();
    Some(Head {
        folder: PathBuf::from(folder),
        title,
    })
}

/// Up to `max` bytes from `start`, split into lines. A last piece with no newline after it
/// is partial (the cut, or a line still being written) and is dropped.
fn read_lines(file: &mut File, start: u64, max: u64) -> Option<Vec<Vec<u8>>> {
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    let mut lines: Vec<Vec<u8>> = bytes.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
    lines.pop();
    Some(lines)
}

fn parse(line: Vec<u8>) -> Option<Value> {
    serde_json::from_slice(&line).ok()
}

fn kind(v: &Value) -> Option<&str> {
    v.get("type")?.as_str()
}

/// A line's `cwd`, when it is an absolute path.
fn cwd(v: &Value) -> Option<&str> {
    v.get("cwd")?
        .as_str()
        .filter(|c| Path::new(c).is_absolute())
}

/// The cleaned title a `kind` line holds in `field`, when not empty.
fn titled(v: &Value, of: &str, field: &str) -> Option<String> {
    if kind(v)? != of {
        return None;
    }
    Some(clean(v.get(field)?.as_str()?)).filter(|t| !t.is_empty())
}

/// A user line's prompt, when it's one the user typed: not meta, and not a command or
/// other markup (text starting with `<`).
fn prompt(v: &Value) -> Option<String> {
    if kind(v)? != "user" || v.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = v.pointer("/message/content")?;
    let text = match content {
        Value::String(s) => s.as_str(),
        Value::Array(items) => items
            .iter()
            .find(|i| i.get("type").and_then(Value::as_str) == Some("text"))?
            .get("text")?
            .as_str()?,
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') {
        return None;
    }
    Some(clean(text))
}

/// One line: whitespace runs become one space, control chars go, and past `TITLE_CHARS`
/// it's cut and ends in `…`.
fn clean(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    let line = words.join(" ");
    if line.chars().count() <= TITLE_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(TITLE_CHARS - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// Lists the conversations of Claude stores, `<store>/projects/*/<id>.jsonl`. It remembers
/// each transcript's length and modification time, and reads one again only when either
/// changed.
#[derive(Default)]
pub struct Scanner {
    seen: HashMap<PathBuf, (u64, SystemTime, Option<FoundConversation>)>,
    reads: usize,
}

impl Scanner {
    /// Every conversation in `stores`, newest first. A transcript whose name isn't a safe
    /// id or starts with `agent-` (an old subagent file), or that `read_head` refuses, isn't
    /// listed. Transcripts gone since the last scan are
    /// forgotten.
    pub fn scan(&mut self, stores: &[PathBuf]) -> Vec<FoundConversation> {
        let mut next = HashMap::new();
        for store in stores {
            for path in transcripts(store) {
                if next.contains_key(&path) {
                    continue;
                }
                let Some(meta) = fs::metadata(&path).ok().filter(fs::Metadata::is_file) else {
                    continue;
                };
                let (len, Ok(mtime)) = (meta.len(), meta.modified()) else {
                    continue;
                };
                let found = match self.seen.remove(&path) {
                    Some((l, m, found)) if l == len && m == mtime => found,
                    _ => {
                        self.reads += 1;
                        found(store, &path, mtime)
                    }
                };
                next.insert(path, (len, mtime, found));
            }
        }
        self.seen = next;
        let mut all: Vec<FoundConversation> = self
            .seen
            .values()
            .filter_map(|(_, _, found)| found.clone())
            .collect();
        all.sort_by(|a, b| {
            b.last_used
                .cmp(&a.last_used)
                .then_with(|| a.store.cmp(&b.store))
                .then_with(|| a.id.cmp(&b.id))
        });
        all
    }

    /// How many transcripts this scanner has read.
    pub fn reads(&self) -> usize {
        self.reads
    }
}

/// `<store>/projects/*/<id>.jsonl` with a safe id, not `agent-…`. Directory reads only.
fn transcripts(store: &Path) -> Vec<PathBuf> {
    let Ok(slots) = fs::read_dir(store.join("projects")) else {
        return Vec::new();
    };
    slots
        .flatten()
        .filter_map(|slot| fs::read_dir(slot.path()).ok())
        .flat_map(|files| files.flatten().map(|f| f.path()))
        .filter(|path| {
            path.extension().is_some_and(|e| e == "jsonl")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|id| safe_id(id) && !id.starts_with("agent-"))
        })
        .collect()
}

fn found(store: &Path, path: &Path, mtime: SystemTime) -> Option<FoundConversation> {
    let head = read_head(path)?;
    let at = mtime.duration_since(UNIX_EPOCH).ok()?;
    Some(FoundConversation {
        store: store.to_path_buf(),
        id: path.file_stem()?.to_str()?.to_string(),
        folder: head.folder,
        title: head.title,
        last_used: UtcMs(i64::try_from(at.as_millis()).ok()?),
        transcript: path.to_path_buf(),
    })
}
