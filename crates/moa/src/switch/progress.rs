//! Where a switch got to, on disk: `~/.local/share/moa/switch/<stamp>/progress`, a small
//! JSON file the steps keep up to date, and `switch/current`, which names the stamp of the
//! last switch. A switch stopped part-way (a Ctrl-C, a failure at step 6 or later) leaves
//! what `moa switch back` needs to take it back: the brains whose import completed, what was
//! moved aside and where, and the spike consoles' own commands. It holds paths, brain names
//! and step numbers, never a record.

use std::path::{Path, PathBuf};

use moa_platform::Paths;
use moa_platform::fs::write_if_changed;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Step `step` is under way (or the switch was stopped in it).
    Running,
    /// Step `step` failed and `moa switch back` takes it back.
    Stopped,
    /// All nine steps went.
    Done,
    /// A failure in steps 1–5 was undone.
    Undone,
}

/// A file moved aside: from where, to where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// A spike console step 4 stopped: its brain, its pane and the file holding its command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Console {
    pub brain: String,
    pub pane: String,
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub stamp: String,
    pub state: State,
    /// The step under way, stopped in, or (done) the last.
    pub step: u8,
    /// The brains whose import completed.
    pub imported: Vec<String>,
    /// Old v1 files moved aside at step 5 (`backups/pre-switch-<stamp>.db*`).
    pub set_aside: Vec<Moved>,
    /// The old moa.toml, moved aside at step 3.
    pub toml_bak: Option<PathBuf>,
    /// The old `default.md`, moved aside at step 5.
    pub scope_bak: Option<PathBuf>,
    pub consoles: Vec<Console>,
}

/// `switch/`, where every switch's folder is.
pub fn switch_dir(paths: &Paths) -> PathBuf {
    paths.data_dir().join("switch")
}

fn current_file(paths: &Paths) -> PathBuf {
    switch_dir(paths).join("current")
}

/// Writes `progress` into the switch's folder `dir` (atomically, 0600).
pub fn save(dir: &Path, progress: &Progress) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(progress).map_err(std::io::Error::other)?;
    write_if_changed(&dir.join("progress"), &format!("{text}\n")).map(drop)
}

/// Points `switch/current` at `stamp`.
pub fn point(paths: &Paths, stamp: &str) -> std::io::Result<()> {
    write_if_changed(&current_file(paths), &format!("{stamp}\n")).map(drop)
}

/// The last switch's progress, if `switch/current` names one. `Err` when it names one that
/// can't be read.
pub fn current(paths: &Paths) -> Result<Option<Progress>, ()> {
    let Ok(stamp) = std::fs::read_to_string(current_file(paths)) else {
        return Ok(None);
    };
    let file = switch_dir(paths).join(stamp.trim()).join("progress");
    let text = std::fs::read_to_string(file).map_err(drop)?;
    serde_json::from_str(&text).map(Some).map_err(drop)
}

/// What the preflight says when the last switch stopped part-way: neither done nor undone.
pub fn refusal(paths: &Paths) -> Option<String> {
    match current(paths) {
        Ok(Some(p)) if matches!(p.state, State::Running | State::Stopped) => Some(format!(
            "an earlier switch stopped at step {}/9; run moa switch back first",
            p.step
        )),
        Ok(_) => None,
        Err(()) => Some(
            "an earlier switch left a progress file moa can't read; run moa switch back first"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_stopped_part_way_is_refused_until_it_is_settled() {
        let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let paths = Paths::with_root(root.path());
        assert_eq!(refusal(&paths), None);
        let dir = switch_dir(&paths).join("20261129T000000Z");
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = Progress {
            stamp: "20261129T000000Z".into(),
            state: State::Running,
            step: 3,
            imported: vec![],
            set_aside: vec![],
            toml_bak: Some(root.path().join(".config/moa/moa.toml.bak-x")),
            scope_bak: None,
            consoles: vec![],
        };
        save(&dir, &p).unwrap();
        point(&paths, &p.stamp).unwrap();
        assert_eq!(
            refusal(&paths).as_deref(),
            Some("an earlier switch stopped at step 3/9; run moa switch back first")
        );
        assert_eq!(current(&paths).unwrap(), Some(p.clone()));
        for (state, refused) in [
            (State::Stopped, true),
            (State::Done, false),
            (State::Undone, false),
        ] {
            p.state = state;
            save(&dir, &p).unwrap();
            assert_eq!(refusal(&paths).is_some(), refused, "{state:?}");
        }
        std::fs::write(dir.join("progress"), "{").unwrap();
        assert!(refusal(&paths).unwrap().contains("can't read"));
        let text = std::fs::read_to_string(current_file(&paths)).unwrap();
        assert_eq!(text, "20261129T000000Z\n");
    }
}
