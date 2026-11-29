//! The marks that prove which files are a brain's own, wherever a cut left each one: the
//! set-aside's (`<stamp>/<b>.set-aside`, written by `moa switch` step 5 before it moves the
//! old v1 brain aside) and the give-back's (`<stamp>/<b>.given-back`, written by `moa switch
//! back` before it moves that brain back). Each holds, by the file's ending (`""` for the DB,
//! `-wal`, `-shm`, `-journal`), the file's device, inode, length and modification time: a
//! rename keeps all four, and an inode reused by another file doesn't match them all.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use moa_platform::fs::write_if_changed;
use serde::{Deserialize, Serialize};

/// What tells one file from another, across a rename.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_ns: i64,
}

/// The file at `path` (not followed if it's a link), or `None` when there is none.
pub fn id_of(path: &Path) -> Option<FileId> {
    let m = fs::symlink_metadata(path).ok()?;
    Some(FileId {
        dev: m.dev(),
        ino: m.ino(),
        len: m.len(),
        mtime_ns: m
            .mtime()
            .saturating_mul(1_000_000_000)
            .saturating_add(m.mtime_nsec()),
    })
}

/// A mark's files, by ending.
pub type Marked = BTreeMap<String, FileId>;

#[derive(Serialize, Deserialize, Default)]
struct MarkFile {
    files: Marked,
}

pub fn set_aside(dir: &Path, brain: &str) -> PathBuf {
    dir.join(format!("{brain}.set-aside"))
}

pub fn given_back(dir: &Path, brain: &str) -> PathBuf {
    dir.join(format!("{brain}.given-back"))
}

/// The mark at `path`: empty when there is none, or it can't be read (it then proves
/// nothing).
pub fn read(path: &Path) -> Marked {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<MarkFile>(&t).ok())
        .map(|m| m.files)
        .unwrap_or_default()
}

/// Writes the mark at `path` (atomically, 0600): `files`, each ending with its file's id.
pub fn write(path: &Path, files: &Marked) -> std::io::Result<()> {
    let text = serde_json::to_string(&MarkFile {
        files: files.clone(),
    })
    .map_err(std::io::Error::other)?;
    write_if_changed(path, &text).map(drop)
}

/// The ids of `base` with each of `ends` after its name, for the files that are there.
pub fn ids(base: &Path, ends: &[&str]) -> Marked {
    ends.iter()
        .filter_map(|end| {
            let mut s = base.as_os_str().to_owned();
            s.push(end);
            Some((end.to_string(), id_of(Path::new(&s))?))
        })
        .collect()
}

/// Whether the file at `path` is the one `marked` holds for `end`.
pub fn proves(marked: &Marked, end: &str, path: &Path) -> bool {
    match (marked.get(end), id_of(path)) {
        (Some(want), Some(have)) => *want == have,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_proves_a_file_across_a_rename_and_nothing_else() {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let db = dir.path().join("moa.db");
        fs::write(&db, b"a brain").unwrap();
        fs::write(dir.path().join("moa.db-wal"), b"its log").unwrap();
        let marked = ids(&db, &["", "-wal", "-shm"]);
        assert_eq!(marked.len(), 2);
        let mark = given_back(dir.path(), "work");
        write(&mark, &marked).unwrap();
        let read_back = read(&mark);
        assert_eq!(read_back, marked);
        // Renamed: still the same file.
        let moved = dir.path().join("aside.db");
        fs::rename(&db, &moved).unwrap();
        assert!(proves(&read_back, "", &moved));
        // The same inode, touched since: not the file the mark holds.
        let f = fs::File::options().write(true).open(&moved).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(!proves(&read_back, "", &moved));
        assert!(!proves(&read_back, "-shm", &moved));
        assert!(read(&dir.path().join("none")).is_empty());
    }
}
