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
    /// `moa switch back` is under way (or was stopped in it), at the step `back` says.
    Backing,
}

/// Where a `moa switch back` got to: the switch's own state before it began, the steps it
/// finished, and the brains it found a moa of the switch's running on (they ran, whatever
/// the switch's step says).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackRun {
    pub from: State,
    pub step: u8,
    #[serde(default)]
    pub ran: Vec<String>,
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
    /// The spike's panels step 1 saw (every tagged pane but an agent in the cockpit's spot):
    /// what step 7 ends, and what `moa switch back` ends before it freezes a spike DB they
    /// may hold open.
    #[serde(default)]
    pub panels: Vec<Panel>,
    /// A switch back's own progress, once one began.
    #[serde(default)]
    pub back: Option<BackRun>,
    /// The scope file step 5 copies to `~/.config/moa/default.md`, recorded before the copy.
    #[serde(default)]
    pub scope_copy: Option<PathBuf>,
}

/// A spike panel step 1 saw: its brain and its pane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub brain: String,
    pub pane: String,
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

/// The last switch's progress, if `switch/current` names one whose folder still holds it. A
/// folder or progress file that's gone (its backups removed) is no earlier switch; `Err` when
/// one is there but can't be read.
pub fn current(paths: &Paths) -> Result<Option<Progress>, ()> {
    let Ok(stamp) = std::fs::read_to_string(current_file(paths)) else {
        return Ok(None);
    };
    let file = switch_dir(paths).join(stamp.trim()).join("progress");
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    serde_json::from_str(&text).map(Some).map_err(drop)
}

/// Whether the switch flag is there: `Err` when moa can't look (its folder can't be read),
/// which is never taken for no flag.
pub fn flag_state(paths: &Paths) -> Result<bool, ()> {
    match paths.live_flag().symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
    }
}

/// Whether `p` stopped before it changed anything but its backups: in step 1 or 2 (a
/// Ctrl-C, or an `undone` that couldn't be saved), with no flag. A flag moa can't look at
/// may be there, so it changed something.
pub fn changed_nothing(p: &Progress, paths: &Paths) -> bool {
    matches!(p.state, State::Running | State::Stopped)
        && p.step <= 2
        && flag_state(paths) == Ok(false)
}

/// What the preflight says when the last switch stopped part-way: neither done nor undone,
/// and past changing nothing. Never for a home that was never switched.
pub fn refusal(paths: &Paths) -> Option<String> {
    match current(paths) {
        Ok(Some(p)) if changed_nothing(&p, paths) => None,
        Ok(Some(p)) if matches!(p.state, State::Running | State::Stopped) => Some(format!(
            "an earlier switch stopped at step {}/9; run moa switch back first",
            p.step
        )),
        Ok(Some(p)) if p.state == State::Backing => Some(format!(
            "an earlier switch back stopped at step {}/6; run moa switch back again first",
            p.back.as_ref().map_or(0, |b| b.step + 1).min(6)
        )),
        Ok(_) => None,
        Err(()) => Some(
            "an earlier switch left a progress file moa can't read; run moa switch back first"
                .into(),
        ),
    }
}

/// What the switch says about an earlier one that stopped before it changed anything: that
/// it isn't in the way, and where its backups are.
pub fn note(paths: &Paths) -> Option<String> {
    let p = current(paths).ok().flatten()?;
    changed_nothing(&p, paths).then(|| {
        let dir = switch_dir(paths).join(&p.stamp);
        format!(
            "an earlier switch stopped at step {}/9 before it changed anything; its backups \
             are in {}/",
            p.step,
            moa_core::folders::tilde(&dir.to_string_lossy(), paths.home())
        )
    })
}

/// Forgets the switch `stamp` as the last one (it changed nothing): `switch/current` goes
/// when it names that stamp.
pub fn clear(paths: &Paths, stamp: &str) {
    let file = current_file(paths);
    if std::fs::read_to_string(&file).is_ok_and(|s| s.trim() == stamp) {
        let _ = std::fs::remove_file(file);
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
            panels: vec![],
            back: None,
            scope_copy: None,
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
            (State::Backing, true),
        ] {
            p.state = state;
            save(&dir, &p).unwrap();
            assert_eq!(refusal(&paths).is_some(), refused, "{state:?}");
        }
        std::fs::write(dir.join("progress"), "{").unwrap();
        assert!(refusal(&paths).unwrap().contains("can't read"));
        // The stamp's folder gone (its backups removed, as a refusal says they may be): no
        // earlier switch.
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(refusal(&paths), None);
        let text = std::fs::read_to_string(current_file(&paths)).unwrap();
        assert_eq!(text, "20261129T000000Z\n");
    }

    fn running_at(paths: &Paths, step: u8) {
        let p = Progress {
            stamp: "20261129T000000Z".into(),
            state: State::Running,
            step,
            imported: vec![],
            set_aside: vec![],
            toml_bak: None,
            scope_bak: None,
            consoles: vec![],
            panels: vec![],
            back: None,
            scope_copy: None,
        };
        let dir = switch_dir(paths).join(&p.stamp);
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &p).unwrap();
        point(paths, &p.stamp).unwrap();
    }

    /// A switch stopped before step 3 changed nothing but its backups: with no flag, no
    /// switch back is asked for. One stopped later, or with the flag, still is.
    #[test]
    fn a_switch_stopped_before_it_changed_anything_isnt_sent_to_switch_back() {
        let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let paths = Paths::with_root(root.path());
        running_at(&paths, 2);
        assert_eq!(refusal(&paths), None);
        let said = note(&paths).expect("a note");
        assert!(
            said.contains("stopped at step 2/9 before it changed anything"),
            "{said}"
        );
        assert!(
            said.contains("~/.local/share/moa/switch/20261129T000000Z/"),
            "{said}"
        );
        running_at(&paths, 1);
        assert_eq!(refusal(&paths), None);
        clear(&paths, "another");
        assert!(current_file(&paths).exists());
        clear(&paths, "20261129T000000Z");
        assert!(!current_file(&paths).exists());
        assert_eq!(note(&paths), None);

        running_at(&paths, 3);
        assert!(refusal(&paths).is_some());
        assert_eq!(note(&paths), None);
        running_at(&paths, 4);
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        std::fs::write(paths.live_flag(), "/tmp/nowhere/moa\n").unwrap();
        assert_eq!(
            refusal(&paths).as_deref(),
            Some("an earlier switch stopped at step 4/9; run moa switch back first")
        );
        // The flag up, even an early stop is switch back's.
        running_at(&paths, 2);
        assert!(refusal(&paths).is_some());
    }

    /// Only a flag that isn't there is no flag: one moa can't look at (its folder unreadable)
    /// might be there, so an early stop is still sent to switch back.
    #[test]
    fn a_flag_that_cant_be_looked_at_isnt_taken_for_none() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let paths = Paths::with_root(root.path());
        running_at(&paths, 2);
        assert_eq!(refusal(&paths), None);
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        let locked = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(paths.state_dir(), locked).unwrap();
        let refused = refusal(&paths);
        let noted = note(&paths);
        let open = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(paths.state_dir(), open).unwrap();
        assert!(refused.is_some(), "{refused:?}");
        assert_eq!(noted, None);
    }
}
