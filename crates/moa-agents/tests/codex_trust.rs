//! Whether Codex has a folder trusted, read from `<store>/config.toml` and never written.
//! The stores are temp folders; the folders are made-up.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use moa_agents::codex::trust;
use moa_core::model::Trust;

fn canonical(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// A store holding `config` as its `config.toml` (none: no file), and the folder
/// `<tmp>/lantern` it is asked about, which exists.
struct Rig {
    tmp: tempfile::TempDir,
    store: PathBuf,
    root: PathBuf,
}

fn rig(config: Option<&[u8]>) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join(".codex-c");
    let root = tmp.path().join("lantern");
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(&root).unwrap();
    if let Some(config) = config {
        fs::write(store.join("config.toml"), config).unwrap();
    }
    Rig { tmp, store, root }
}

impl Rig {
    fn trust(&self) -> Trust {
        trust(&self.store, &self.root, canonical)
    }
}

/// A `config.toml` with `body` under the entry for `key`.
fn entry(key: &Path, body: &str) -> String {
    format!("[projects.\"{}\"]\n{body}\n", key.display())
}

#[test]
fn a_trusted_entry_is_trusted() {
    let r = rig(None);
    let config = entry(&r.root, "trust_level = \"trusted\"");
    fs::write(r.store.join("config.toml"), config).unwrap();
    assert_eq!(r.trust(), Trust::Trusted);
}

#[test]
fn no_file_is_no_entry() {
    assert_eq!(rig(None).trust(), Trust::NoEntry);
}

#[test]
fn no_projects_or_another_folder_is_no_entry() {
    let r = rig(Some(b"model = \"gpt-x\"\n"));
    assert_eq!(r.trust(), Trust::NoEntry);
    let other = r.tmp.path().join("kiln");
    let config = entry(&other, "trust_level = \"trusted\"");
    fs::write(r.store.join("config.toml"), config).unwrap();
    assert_eq!(r.trust(), Trust::NoEntry);
}

#[test]
fn an_entry_spelled_through_a_link_is_the_folder() {
    let r = rig(None);
    let link = r.tmp.path().join("link");
    symlink(&r.root, &link).unwrap();
    let config = entry(&link, "trust_level = \"trusted\"");
    fs::write(r.store.join("config.toml"), config).unwrap();
    assert_eq!(r.trust(), Trust::Trusted);
}

#[test]
fn an_entry_of_another_kind_gives_no_warning() {
    let r = rig(None);
    let bodies = ["trust_level = \"untrusted\"", "trust_level = 1", "note = 2"];
    for body in bodies {
        fs::write(r.store.join("config.toml"), entry(&r.root, body)).unwrap();
        assert_eq!(r.trust(), Trust::Unknown, "{body}");
    }
    let config = format!("[projects]\n\"{}\" = \"x\"\n", r.root.display());
    fs::write(r.store.join("config.toml"), config).unwrap();
    assert_eq!(r.trust(), Trust::Unknown);
}

#[test]
fn a_file_moa_cant_read_gives_no_warning() {
    let r = rig(Some(&[0xff, 0xfe, b'=', 0x80]));
    assert_eq!(r.trust(), Trust::Unknown, "not UTF-8");
    for text in ["projects = [", "projects = \"x\""] {
        fs::write(r.store.join("config.toml"), text).unwrap();
        assert_eq!(r.trust(), Trust::Unknown, "{text}");
    }
    fs::remove_file(r.store.join("config.toml")).unwrap();
    fs::create_dir(r.store.join("config.toml")).unwrap();
    assert_eq!(r.trust(), Trust::Unknown, "a folder");
}

#[test]
fn the_file_is_never_written() {
    let r = rig(None);
    let config = entry(&r.root, "trust_level = \"trusted\"");
    let path = r.store.join("config.toml");
    fs::write(&path, &config).unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    for _ in 0..10 {
        assert_eq!(r.trust(), Trust::Trusted);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
    let names: Vec<_> = fs::read_dir(&r.store).unwrap().collect();
    assert_eq!(names.len(), 1, "no other file appears");
}
