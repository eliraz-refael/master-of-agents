//! `moa switch back` (L7, call 21): the user's way home from any state a switch leaves,
//! including one cut short. It reads where the switch got to (`progress`) and what is on
//! disk, and runs six steps in order, each skipped when it is done already, so a run after a
//! failure picks up where the last one stopped:
//!
//! 1. end the spike's panels step 1 saw (they may hold a spike DB open), stop moa's daemons
//!    and take them off the login items, and hold every brain until the flag is gone;
//! 2. back up each frozen spike DB (`VACUUM INTO`), then rename it and the files beside it to
//!    `<db>.frozen-<stamp>`; or, when no moa ever ran (the switch stopped before step 6),
//!    put this switch's v1 brains away in its folder and give back the ones it set aside;
//! 3. write v1's brains back to the spike's paths (only once moa ran);
//! 4. remove the flag (a switch cut short before step 6 also gets its old moa.toml back);
//! 5. move every agent out of moa's cockpit, then close moa's panels and its hidden session,
//!    and start the spike's stopped consoles again;
//! 6. source the spike's `tmux.conf` and run its own `moactl layout apply` in each brain.
//!
//! What it never does: kill a pane that isn't one of moa's panels or the spike's own panels
//! step 1 saw; freeze or rename a spike DB with no v1 brain behind it; delete a file of
//! anyone's (what it takes away goes to the switch's folder).

use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use moa_client::{Client, ClientError, ClientOptions, OnMismatch, UPGRADE_WAIT};
use moa_core::config::{BrainName, Config};
use moa_core::folders::tilde;
use moa_core::panel::View;
use moa_core::state::CallerInfo;
use moa_platform::fs::write_if_changed;
use moa_platform::{Paths, Spawner, build_id, pid_alive, service};
use moa_store::accounts::AccountMap;
use moa_store::export::{ExportError, ExportReport};
use moa_store::import::{immutable_uri, snapshot_spike};
use moa_store::{Store, sidecars};
use rusqlite::{Connection, OpenFlags};
use tokio::time::timeout;

use super::SwitchArgs;
use super::log::SwitchLog;
use super::progress::{self, Progress, State};
use super::spike::SpikeHome;
use super::spike_tmux::Server;
use super::steps::{IDLE, START_OPTION};
use crate::adopt::{self, ExportFailed};

/// What every way back that went through ends with.
pub const BACK: &str = "the spike is back: run moa (and moa <brain>) in a new terminal tab";

/// What a home with nothing to take back is told.
const ALREADY_BACK: &str = "the spike is already back: there's nothing to undo";

const STEPS: u8 = 6;

/// How long moa's daemons and the spike's ended panels may take to go, and its own
/// `layout apply` to run.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

/// What a SQLite database leaves beside itself, as `sidecars` names them.
const ENDS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// `_moa`'s own shell (`moa_tmux::client::ctl_argv`), as tmux prints its start command.
const HIDDEN_SHELL: &str = "/bin/sh -s";

pub fn run(_args: &SwitchArgs, paths: &Paths) -> Result<(), String> {
    match Back::open(paths)? {
        None => {
            say(ALREADY_BACK);
            Ok(())
        }
        Some(mut back) => back.run_all(),
    }
}

fn say(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// A brain switch back looks after, and the spike DB it had (from moa.toml).
struct BrainAt {
    name: BrainName,
    spike_db: Option<PathBuf>,
}

struct Back {
    paths: Paths,
    p: Progress,
    /// The switch's folder, `switch/<stamp>/`.
    dir: PathBuf,
    log: SwitchLog,
    /// moa's daemons ran on the real brains: the switch got to step 6.
    ran: bool,
    brains: Vec<BrainAt>,
    config: Option<Config>,
    spike: Option<PathBuf>,
    tmux: Option<PathBuf>,
    /// Every brain's lock, from its moa's stop to the flag's removal.
    locks: Vec<(BrainName, File)>,
}

/// One of switch back's steps.
type StepFn = fn(&mut Back) -> Result<Said, String>;

/// A step that went: its line and the lines under it.
struct Said {
    line: String,
    details: Vec<String>,
}

impl Said {
    fn new(line: impl Into<String>) -> Said {
        Said {
            line: line.into(),
            details: Vec::new(),
        }
    }

    fn with(mut self, details: Vec<String>) -> Said {
        self.details = details;
        self
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `<path>` with `end` after its name.
fn with_end(path: &Path, end: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(end);
    PathBuf::from(s)
}

fn there(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// Moves `from` to `to`, never over a file that is there.
fn move_to(from: &Path, to: &Path) -> std::io::Result<()> {
    if there(to) {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
    }
    fs::rename(from, to)
}

impl Back {
    /// What there is to take back. `None`: nothing (no flag, and no switch, or one that
    /// changed nothing or was undone or taken back already).
    fn open(paths: &Paths) -> Result<Option<Back>, String> {
        let flag = progress::flag_state(paths).map_err(|()| {
            "moa can't tell whether it's switched over: the switch flag can't be looked at; \
             nothing was changed"
                .to_string()
        })?;
        let p = match progress::current(paths) {
            Ok(p) => p,
            Err(()) => {
                return Err(
                    "the last switch left a progress file moa can't read, so it can't \
                            tell what that switch changed; nothing was changed"
                        .into(),
                );
            }
        };
        let p = match p {
            None if !flag => return Ok(None),
            None => {
                return Err(
                    "the switch flag is there but the switch's progress file isn't, \
                            so moa can't tell what the switch changed; nothing was changed"
                        .into(),
                );
            }
            Some(p)
                if !flag && (p.state == State::Undone || progress::changed_nothing(&p, paths)) =>
            {
                return Ok(None);
            }
            Some(p) => p,
        };
        let home = paths.home().to_path_buf();
        let config = fs::read_to_string(paths.config_file())
            .ok()
            .and_then(|text| Config::parse(&text, &home).ok());
        let path_env = std::env::var_os("PATH");
        // The spike's folder: where the default brain's spike DB is, else the `moa` on PATH.
        let from_config = config
            .as_ref()
            .and_then(|c| c.brain(&BrainName::default_brain()))
            .and_then(|b| b.spike_db)
            .and_then(|db| Some(db.parent()?.parent()?.to_path_buf()))
            .filter(|dir| dir.join("moa-proto/moa").is_file());
        let spike = from_config.or_else(|| {
            SpikeHome::find(None, &home, path_env.as_deref())
                .ok()
                .map(|h| h.spike)
        });
        let mut names: Vec<BrainName> = vec![BrainName::default_brain()];
        if let Some(c) = &config {
            names.extend(c.brains.keys().cloned());
        }
        let listed = p
            .imported
            .iter()
            .chain(p.consoles.iter().map(|c| &c.brain))
            .chain(p.panels.iter().map(|c| &c.brain));
        names.extend(listed.filter_map(|b| BrainName::parse(b).ok()));
        names.sort();
        names.dedup();
        let brains = names
            .into_iter()
            .map(|name| {
                let spike_db = config
                    .as_ref()
                    .and_then(|c| c.brain(&name))
                    .and_then(|b| b.spike_db)
                    .or_else(|| {
                        let spike = spike.as_ref()?;
                        Some(if name == BrainName::default_brain() {
                            spike.join("master-chat/brain.db")
                        } else {
                            home.join(format!(".local/share/moa/{name}/brain.db"))
                        })
                    });
                BrainAt { name, spike_db }
            })
            .collect();
        Ok(Some(Back {
            dir: progress::switch_dir(paths).join(&p.stamp),
            log: SwitchLog::open(paths),
            ran: p.state == State::Done || p.step >= 6,
            tmux: moa_platform::which("tmux", path_env.as_deref()),
            paths: paths.clone(),
            p,
            brains,
            config,
            spike,
            locks: Vec::new(),
        }))
    }

    fn shown(&self, p: &Path) -> String {
        tilde(&p.to_string_lossy(), self.paths.home())
    }

    fn run_all(&mut self) -> Result<(), String> {
        self.log.line(&format!(
            "switching back from the switch of {}",
            self.p.stamp
        ));
        let steps: [StepFn; STEPS as usize] = [
            Back::stop,
            Back::keep,
            Back::export,
            Back::unflag,
            Back::cockpit,
            Back::spike_cockpit,
        ];
        for (i, step) in steps.iter().enumerate() {
            let n = i + 1;
            match step(self) {
                Ok(said) => {
                    self.log.line(&format!("step {n}/{STEPS}: {}", said.line));
                    for d in &said.details {
                        self.log.line(&format!("  {d}"));
                    }
                }
                Err(line) => {
                    self.log.line(&format!("step {n}/{STEPS} failed: {line}"));
                    let closing = format!(
                        "moa switch back stopped at step {n}/{STEPS}; once that's put right, \
                         run it again: it goes on from there"
                    );
                    self.log.file_only(&closing);
                    return Err(closing);
                }
            }
        }
        // Taken back: no switch to take back again, and nothing in the next one's way.
        self.p.state = State::Undone;
        if progress::save(&self.dir, &self.p).is_err() {
            self.log.line(
                "  the switch's progress couldn't be saved; a second switch back finds nothing \
                 left to do",
            );
        }
        self.log.line(BACK);
        Ok(())
    }

    // --- step 1 --------------------------------------------------------------------

    /// Ends the spike's panels (once moa ran: a freeze follows), stops each brain's moa and
    /// takes it off the login items; each brain is held from here to the flag's removal, so
    /// no moa an agent's forwarded `moactl` starts can take one meanwhile.
    fn stop(&mut self) -> Result<Said, String> {
        let mut details = Vec::new();
        if self.ran {
            let ended = self.end_spike_panels()?;
            if ended > 0 {
                details.push(format!(
                    "{} closed",
                    plural(ended, "of the spike's panels", "of the spike's panels")
                ));
            }
        }
        let rt = crate::ctl::runtime()?;
        let mut stopped = 0;
        let mut unlisted = 0;
        for at in &self.brains {
            let b = &at.name;
            if self.locks.iter().any(|(n, _)| n == b) {
                continue;
            }
            if rt.block_on(stop_daemon(&self.paths, b))? {
                stopped += 1;
            }
            let lock = adopt::take_lock(&self.paths, b)?;
            self.locks.push((b.clone(), lock));
            let outcome = service::uninstall(&self.paths, b.as_str()).map_err(|e| {
                format!("the {b} brain's moa couldn't be taken off the login items: {e}")
            })?;
            if outcome.message != "not installed" {
                unlisted += 1;
            }
        }
        if unlisted > 0 {
            details.push(format!(
                "{} no longer set to start at login",
                plural(unlisted, "brain is", "brains are")
            ));
        }
        Ok(Said::new(match stopped {
            0 => "moa isn't running".to_string(),
            n => format!("stopped moa in {}", plural(n, "brain", "brains")),
        })
        .with(details))
    }

    /// The spike's panels step 1 saw, ended and waited for: one may hold a spike DB open, and
    /// a program holding the frozen file would later remove the new one's `-wal` as it
    /// closes. Never an agent (`agent`), one bound to a session, or a console moa stopped
    /// (it runs nothing); the same guards as step 7's.
    fn end_spike_panels(&self) -> Result<usize, String> {
        let Some(tmux) = &self.tmux else {
            return Ok(0);
        };
        let mut pids = Vec::new();
        for at in &self.brains {
            let b = &at.name;
            let recorded: Vec<&str> = self
                .p
                .panels
                .iter()
                .filter(|p| p.brain == b.as_str())
                .map(|p| p.pane.as_str())
                .collect();
            if recorded.is_empty() {
                continue;
            }
            let server = Server::of(&self.paths, b, tmux)?;
            let Some(rows) = list_panes(&server, b)? else {
                continue;
            };
            for row in rows.iter().filter(|r| recorded.contains(&r.pane.as_str())) {
                let panel_still = !row.panel.is_empty() && row.panel != "agent";
                let stopped_console = row.panel == "console" && is_idle(&row.start);
                if panel_still && row.session.is_empty() && !stopped_console {
                    // Gone meanwhile is as good.
                    let _ = server.run(&["kill-pane", "-t", &row.pane]);
                    pids.push(row.pid);
                }
            }
        }
        let start = Instant::now();
        while pids.iter().any(|&p| pid_alive(p)) {
            if start.elapsed() >= WAIT {
                return Err(format!(
                    "a spike panel didn't close within {} s; close it, then run moa switch back \
                     again",
                    WAIT.as_secs()
                ));
            }
            std::thread::sleep(POLL);
        }
        Ok(pids.len())
    }

    // --- step 2 --------------------------------------------------------------------

    /// The brains whose import went through and whose v1 brain is there: the ones moa wrote
    /// to, and the only ones whose spike DB is frozen and written back.
    fn exported(&self) -> Vec<(BrainName, PathBuf)> {
        self.brains
            .iter()
            .filter(|at| self.p.imported.iter().any(|b| b == at.name.as_str()))
            .filter(|at| there(&self.paths.db(at.name.as_str())))
            .filter_map(|at| Some((at.name.clone(), at.spike_db.clone()?)))
            .collect()
    }

    fn keep(&mut self) -> Result<Said, String> {
        if !self.ran {
            return self.put_away();
        }
        let todo = self.exported();
        // Nothing is frozen that step 3 couldn't write back.
        if !todo.is_empty() && self.config.is_none() {
            return Err(
                "moa.toml can't be read, so moa's brains can't be written back for the spike"
                    .into(),
            );
        }
        let mut frozen = 0;
        for (b, db) in todo {
            frozen += usize::from(self.freeze(&b, &db)?);
        }
        let mut said = Said::new(format!(
            "the spike's brains as they were are kept beside them, and backed up in {}/",
            self.shown(&self.dir)
        ));
        if frozen == 0 {
            said = said.with(vec!["they were kept already".into()]);
        }
        Ok(said)
    }

    /// A frozen spike DB: backed up with `VACUUM INTO` into the switch's folder, then it and
    /// the files beside it renamed to `<db>.frozen-<stamp>`, the files beside it first (a cut
    /// short rename leaves the DB itself, and a run again finishes it). `false`: done already.
    fn freeze(&self, b: &BrainName, db: &Path) -> Result<bool, String> {
        let frozen = with_end(db, &format!(".frozen-{}", self.p.stamp));
        if there(&frozen) {
            return Ok(false);
        }
        let name = moa_store::file_name_of(db);
        if !there(db) {
            if let Some(beside) = sidecars(db).iter().find(|p| there(p)) {
                return Err(format!(
                    "the {b} brain's spike files are odd: {} is there without {name}; move it \
                     away, then run moa switch back again",
                    moa_store::file_name_of(beside)
                ));
            }
            // No spike DB to freeze: the export makes one.
            return Ok(false);
        }
        let backup = self.dir.join(format!("{b}.frozen.db"));
        if !there(&backup) {
            let tmp = with_end(&backup, ".tmp");
            for p in std::iter::once(tmp.clone()).chain(sidecars(&tmp)) {
                let _ = fs::remove_file(p);
            }
            snapshot_spike(db, &tmp).map_err(|e| {
                format!(
                    "the {b} brain's spike database couldn't be backed up: {}",
                    adopt::import_err(e)
                )
            })?;
            fs::rename(&tmp, &backup)
                .map_err(|_| format!("the {b} brain's spike database couldn't be backed up"))?;
        }
        let failed = || format!("the {b} brain's spike database couldn't be set aside");
        for end in ENDS {
            let from = with_end(db, end);
            if there(&from) {
                move_to(&from, &with_end(&frozen, end)).map_err(|_| failed())?;
            }
        }
        move_to(db, &frozen).map_err(|_| failed())?;
        Ok(true)
    }

    /// No moa ran, so the spike's DBs hold everything: none is frozen or written. This
    /// switch's v1 brains go to its folder (imported, or half-made), and the old v1 brains it
    /// set aside come back where their place is free.
    fn put_away(&mut self) -> Result<Said, String> {
        let mut details = Vec::new();
        for at in &self.brains {
            let b = &at.name;
            let db = self.paths.db(b.as_str());
            if !there(&db) {
                continue;
            }
            let what = if self.p.imported.iter().any(|n| n == b.as_str()) {
                "imported"
            } else if self.p.step >= 5 && self.made_by_this_switch(b, &db) {
                "unfinished"
            } else {
                // An older brain the switch never reached: it stays.
                continue;
            };
            let to = self.dir.join(format!("{b}.{what}.db"));
            let failed = || format!("the {b} brain's new moa.db couldn't be put away");
            for end in ENDS {
                let from = with_end(&db, end);
                if there(&from) {
                    move_to(&from, &with_end(&to, end)).map_err(|_| failed())?;
                }
            }
            move_to(&db, &to).map_err(|_| failed())?;
            details.push(format!(
                "the {b} brain's {} moa.db is {}",
                if what == "imported" {
                    "imported"
                } else {
                    "half-made"
                },
                self.shown(&to)
            ));
        }
        let back = self.give_back_set_aside()?;
        if back > 0 {
            details.push(format!(
                "{} set aside by the switch {} back",
                plural(back, "old moa.db", "old moa.dbs"),
                if back == 1 { "is" } else { "are" }
            ));
        }
        Ok(
            Said::new("moa never ran on the spike's brains, so nothing of moa's is kept")
                .with(details),
        )
    }

    /// Whether `db`, a brain the switch's progress doesn't list as imported, was made by this
    /// switch: it set an old one aside first, or the import record in it (if it can be read)
    /// is from after the switch began. One that can't be read is taken for this switch's: it
    /// goes to the switch's folder, where nothing is lost.
    fn made_by_this_switch(&self, b: &BrainName, db: &Path) -> bool {
        let moved = self.p.set_aside.iter().any(|m| m.from == db)
            || there(
                &self
                    .paths
                    .backups(b.as_str())
                    .join(format!("pre-switch-{}.db", self.p.stamp)),
            );
        if moved {
            return true;
        }
        let began = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", &self.p.stamp)
            .ok()
            .and_then(|t| t.to_zoned(jiff::tz::TimeZone::UTC).ok())
            .map(|z| z.timestamp().as_millisecond());
        let at = Connection::open_with_flags(
            immutable_uri(db),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT value FROM meta WHERE key = 'spike_import'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
        })
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
        .and_then(|v| v.get("at")?.as_i64());
        !matches!((at, began), (Some(at), Some(began)) if at < began)
    }

    /// The old v1 files the switch set aside (`backups/pre-switch-<stamp>.db*`, from the
    /// progress or found on disk), each brain's put back only when its `moa.db` and every
    /// file beside it are free.
    fn give_back_set_aside(&self) -> Result<usize, String> {
        let mut back = 0;
        for at in &self.brains {
            let b = at.name.as_str();
            let db = self.paths.db(b);
            let aside = self
                .paths
                .backups(b)
                .join(format!("pre-switch-{}.db", self.p.stamp));
            let mut moved: Vec<(PathBuf, PathBuf)> = std::iter::once("")
                .chain(ENDS)
                .map(|end| (with_end(&db, end), with_end(&aside, end)))
                .filter(|(_, to)| there(to))
                .collect();
            for m in &self.p.set_aside {
                let ours = std::iter::once(db.clone())
                    .chain(sidecars(&db))
                    .any(|p| p == m.from);
                if ours && there(&m.to) && !moved.iter().any(|(_, to)| *to == m.to) {
                    moved.push((m.from.clone(), m.to.clone()));
                }
            }
            if moved.is_empty() {
                continue;
            }
            let free = std::iter::once(db.clone())
                .chain(sidecars(&db))
                .all(|p| !there(&p));
            if !free {
                continue;
            }
            // The files beside it first, the DB last: a DB never comes back before its log.
            moved.sort_by_key(|(from, _)| *from == db);
            for (from, to) in moved {
                move_to(&to, &from)
                    .map_err(|_| format!("the {b} brain's old moa.db couldn't be put back"))?;
            }
            back += 1;
        }
        Ok(back)
    }

    // --- step 3 --------------------------------------------------------------------

    fn export(&mut self) -> Result<Said, String> {
        if !self.ran {
            return Ok(Said::new(
                "the spike's own brains were never changed: no moa ran on them",
            ));
        }
        let todo = self.exported();
        if todo.is_empty() {
            return Ok(Said::new("moa had no brain to write back for the spike"));
        }
        let home = self.paths.home().to_path_buf();
        let config = self
            .config
            .as_ref()
            .ok_or("moa.toml can't be read, so moa's brains can't be written back for the spike")?;
        let mut details = Vec::new();
        for (b, db) in &todo {
            let accounts = AccountMap::from_config(config, &home);
            if let Some(report) = self.write_back(b, db, accounts)? {
                let sessions = report
                    .tables
                    .iter()
                    .find(|t| t.table == "sessions")
                    .map_or(0, |t| t.imported);
                details.push(format!(
                    "the {b} brain: {}",
                    plural(sessions, "session", "sessions")
                ));
            }
        }
        Ok(Said::new("wrote moa's brains back for the spike").with(details))
    }

    /// v1's brain `b` written for the spike at its path `db`: into a file beside it first,
    /// then linked into place only if nothing is there, so the spike's path never holds half
    /// an export. A file at the spike's path or beside it (a spike program that still had the
    /// frozen DB open) stops it, with nothing written. `None`: written already.
    fn write_back(
        &self,
        b: &BrainName,
        db: &Path,
        accounts: AccountMap,
    ) -> Result<Option<ExportReport>, String> {
        let done = self.dir.join(format!("{b}.exported"));
        let tmp = with_end(db, &format!(".export-{}", self.p.stamp));
        let clear_tmp = || {
            for p in std::iter::once(tmp.clone()).chain(sidecars(&tmp)) {
                let _ = fs::remove_file(p);
            }
        };
        let same = |a: &Path, b: &Path| match (fs::metadata(a), fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.ino() == y.ino() && x.dev() == y.dev(),
            _ => false,
        };
        if there(&done) || same(&tmp, db) {
            let _ = write_if_changed(&done, "");
            clear_tmp();
            return Ok(None);
        }
        adopt::pause_for_tests();
        let refused = |e: ExportError| format!("the {b} brain couldn't be written back: {e}");
        if let Some(p) = std::iter::once(db.to_path_buf())
            .chain(sidecars(db))
            .find(|p| there(p))
        {
            return Err(refused(ExportError::Exists(p)));
        }
        clear_tmp();
        let held = self
            .locks
            .iter()
            .find(|(n, _)| n == b)
            .map(|(_, f)| f)
            .ok_or_else(|| format!("the {b} brain's lock isn't held"))?;
        let from = self.paths.db(b.as_str());
        let report = adopt::export_held(&from, &tmp, accounts, None, held).map_err(|e| {
            clear_tmp();
            match e {
                ExportFailed::Export(e) => refused(e),
                ExportFailed::Other(line) => {
                    format!("the {b} brain couldn't be written back: {line}")
                }
            }
        })?;
        if let Err(e) = fs::hard_link(&tmp, db) {
            clear_tmp();
            return Err(match e.kind() {
                std::io::ErrorKind::AlreadyExists => refused(ExportError::Exists(db.to_path_buf())),
                _ => format!(
                    "the {b} brain couldn't be written back: its file couldn't be put in place"
                ),
            });
        }
        let _ = write_if_changed(&done, "");
        clear_tmp();
        Ok(Some(report))
    }

    // --- step 4 --------------------------------------------------------------------

    /// Removes the flag, then lets the brains go. A switch cut short before moa ran also
    /// gets the moa.toml and `default.md` it moved aside back (its own go to its folder). The
    /// hooks the spike forwarded while the flag was up are kept in the switch's folder: no
    /// later switch drains them, and the spike never gets them twice.
    fn unflag(&mut self) -> Result<Said, String> {
        let mut details = Vec::new();
        if !self.ran && matches!(self.p.state, State::Running | State::Stopped) {
            details.extend(self.put_back_config()?);
        }
        let flag = self.paths.live_flag();
        let line = match fs::remove_file(&flag) {
            Ok(()) => "removed the switch flag",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "the switch flag is gone",
            Err(_) => {
                return Err(format!(
                    "the switch flag couldn't be removed: remove {} yourself, then run moa \
                     switch back again",
                    self.shown(&flag)
                ));
            }
        };
        // No moa may start on the real brains from here.
        self.locks.clear();
        let mut kept = 0;
        for at in &self.brains {
            let spool = self.paths.spool(at.name.as_str());
            if !there(&spool) {
                continue;
            }
            let to = (1..)
                .map(|i| match i {
                    1 => self.dir.join(format!("{}.spool-back.jsonl", at.name)),
                    i => self.dir.join(format!("{}.spool-back-{i}.jsonl", at.name)),
                })
                .find(|p| !there(p))
                .unwrap_or_default();
            move_to(&spool, &to).map_err(|_| {
                format!(
                    "the hooks waiting for the {} brain's moa couldn't be put away",
                    at.name
                )
            })?;
            kept += 1;
        }
        if kept > 0 {
            details.push(format!(
                "the hooks that came for moa meanwhile are kept in {}/",
                self.shown(&self.dir)
            ));
        }
        Ok(Said::new(line).with(details))
    }

    /// moa.toml and `default.md` as they were before the switch: what the switch wrote goes
    /// to its folder (`*.switch`), and what it moved aside (`*.bak-<stamp>`) comes back. The
    /// moa.toml moa finds is the switch's when the flag is up or the old one was moved
    /// aside: step 3 writes it after that move and before the flag. A run again finds its
    /// own copy kept, and only finishes the move back.
    fn put_back_config(&self) -> Result<Vec<String>, String> {
        let cfg = self.paths.config_dir();
        let mut said = Vec::new();
        let toml = self.paths.config_file();
        let bak = cfg.join(format!("moa.toml.bak-{}", self.p.stamp));
        let kept = self.dir.join("moa.toml.switch");
        let flag_up = progress::flag_state(&self.paths) == Ok(true);
        if !there(&kept) && there(&toml) && (there(&bak) || flag_up) {
            move_to(&toml, &kept).map_err(|_| "the switch's moa.toml couldn't be put away")?;
            said.push(format!("the switch's moa.toml is {}", self.shown(&kept)));
        }
        if there(&bak) && !there(&toml) {
            move_to(&bak, &toml).map_err(|_| "the old moa.toml couldn't be put back")?;
            said.push("put the old moa.toml back".into());
        }
        let scope = cfg.join("default.md");
        let scope_bak = cfg.join(format!("default.md.bak-{}", self.p.stamp));
        let scope_kept = self.dir.join("default.md.switch");
        if there(&scope_bak) {
            if there(&scope) && !there(&scope_kept) {
                move_to(&scope, &scope_kept)
                    .map_err(|_| "the switch's default.md couldn't be put away")?;
            }
            if !there(&scope) {
                move_to(&scope_bak, &scope)
                    .map_err(|_| "the old default.md couldn't be put back")?;
                said.push("put the old default.md back".into());
            }
        }
        Ok(said)
    }

    // --- step 5 --------------------------------------------------------------------

    /// The brains' servers that are up, each with its runner.
    fn servers(&self) -> Result<Vec<(BrainName, Server)>, String> {
        let Some(tmux) = &self.tmux else {
            return Err("there's no tmux on your PATH".into());
        };
        let mut out = Vec::new();
        for at in &self.brains {
            let server = Server::of(&self.paths, &at.name, tmux)?;
            if list_panes(&server, &at.name)?.is_some() {
                out.push((at.name.clone(), server));
            }
        }
        Ok(out)
    }

    /// Once moa ran: every agent out of moa's cockpit first, to a tab of its own; then only
    /// moa's panels and its hidden session go. And the spike consoles step 4 stopped run
    /// their own command again.
    fn cockpit(&mut self) -> Result<Said, String> {
        if !self.ran && self.p.consoles.is_empty() {
            return Ok(Said::new("the spike's terminal servers were never changed"));
        }
        let servers = self.servers()?;
        let (mut moved, mut closed, mut started) = (0, 0, 0);
        for (b, server) in &servers {
            if self.ran {
                let (m, c) = self.out_of_cockpit(b, server)?;
                moved += m;
                closed += c;
            }
            started += self.start_consoles(b, server)?;
        }
        let mut details = Vec::new();
        if started > 0 {
            details.push(format!(
                "the spike's moa runs again in {}",
                plural(started, "brain", "brains")
            ));
        }
        if !self.ran {
            return Ok(Said::new("the spike's moa runs as before").with(details));
        }
        details.insert(
            0,
            format!(
                "{} moved to {} of their own, {} closed",
                plural(moved, "agent", "agents"),
                if moved == 1 { "a tab" } else { "tabs" },
                plural(closed, "of moa's panels", "of moa's panels")
            ),
        );
        Ok(
            Said::new("the agents are out of moa's cockpit, and moa's panels are closed")
                .with(details),
        )
    }

    /// One server's cockpit taken apart, agents first: `(agents moved, panels closed)`.
    fn out_of_cockpit(&self, b: &BrainName, server: &Server) -> Result<(usize, usize), String> {
        let bound = bound_panes(&self.paths.db(b.as_str()));
        let unlisted = || format!("the {b} brain's terminal server couldn't be read");
        let rows = list_panes(server, b)?.ok_or_else(unlisted)?;
        let mut moved = 0;
        // Before anything else: every agent in the cockpit, and anything that isn't a panel.
        for row in rows.iter().filter(|r| r.place == "moa\tmoa") {
            if row.is_v1_panel(&bound) || (row.is_spike_panel() && !row.is_agent(&bound)) {
                continue;
            }
            break_out(server, row).map_err(|_| {
                format!("an agent couldn't be moved out of the {b} brain's cockpit")
            })?;
            moved += 1;
        }
        // Only moa's panels die: tagged with a view of moa's, bound to no session.
        let rows = list_panes(server, b)?.ok_or_else(unlisted)?;
        let mut closed = 0;
        for row in rows.iter().filter(|r| r.is_v1_panel(&bound)) {
            if server.run(&["kill-pane", "-t", &row.pane]).is_ok() {
                closed += 1;
            }
        }
        // moa's hidden session: anything in it that isn't moa's goes to a tab first.
        let rows = list_panes(server, b)?.ok_or_else(unlisted)?;
        let hidden: Vec<&PaneRow> = rows.iter().filter(|r| r.session_name() == "_moa").collect();
        if !hidden.is_empty() {
            for row in hidden {
                let own_shell = row.start.trim() == HIDDEN_SHELL
                    && row.view.is_empty()
                    && row.panel.is_empty()
                    && !row.is_agent(&bound);
                if own_shell || row.is_v1_panel(&bound) {
                    continue;
                }
                break_out(server, row).map_err(|_| {
                    format!("a pane couldn't be moved out of the {b} brain's hidden moa session")
                })?;
                moved += 1;
            }
            // It may have gone with its last pane.
            let _ = server.run(&["kill-session", "-t", "=_moa"]);
            if server.run(&["has-session", "-t", "=_moa"]).is_ok() {
                return Err(format!(
                    "moa's hidden session in the {b} brain couldn't be closed"
                ));
            }
        }
        // moa's hooks and its client's name, in case its daemon couldn't take them off.
        for cmd in moa_tmux::conf::unhooks() {
            let args: Vec<&str> = std::iter::once(cmd.name())
                .chain(cmd.argv().iter().map(String::as_str))
                .collect();
            let _ = server.run(&args);
        }
        let _ = server.run(&["set-option", "-gu", "@moa_ctl"]);
        Ok((moved, closed))
    }

    /// The consoles step 4 stopped (by the progress), on this server: each still running
    /// nothing gets its own command back, from the switch's folder; then the pane's copy of
    /// it goes. One that runs its own command already only loses that copy. `1` when one
    /// was started.
    fn start_consoles(&self, b: &BrainName, server: &Server) -> Result<usize, String> {
        let Some(rows) = list_panes(server, b)? else {
            return Ok(0);
        };
        let mut started = 0;
        for c in self.p.consoles.iter().filter(|c| c.brain == b.as_str()) {
            let Some(row) = rows.iter().find(|r| r.pane == c.pane) else {
                // Gone (moa's step 7 closed it): the spike's own layout makes a new one.
                continue;
            };
            if is_idle(&row.start) {
                let failed = || format!("the {b} brain's spike console couldn't be started again");
                // Kept on disk, and on the pane itself.
                let start = fs::read_to_string(&c.file)
                    .ok()
                    .or_else(|| {
                        server
                            .run(&["show-options", "-pqv", "-t", &c.pane, START_OPTION])
                            .ok()
                    })
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(failed)?;
                server
                    .respawn_as_started(&c.pane, &start)
                    .map_err(|_| failed())?;
                started = 1;
            }
            let _ = server.run(&["set", "-pu", "-t", &c.pane, START_OPTION]);
        }
        Ok(started)
    }

    // --- step 6 --------------------------------------------------------------------

    /// Once moa ran: the spike's `tmux.conf` sourced on each server (moa's own `moa` key
    /// table taken off first: the spike's binds its own), and the spike's own `moactl layout
    /// apply` run for each brain, which builds its cockpit around the agents.
    fn spike_cockpit(&mut self) -> Result<Said, String> {
        if !self.ran {
            return Ok(Said::new("the spike's cockpit was never changed"));
        }
        let spike = self
            .spike
            .clone()
            .ok_or("the spike's folder can't be found")?;
        let conf = spike.join("moa-proto/tmux.conf");
        let conf_text = conf.to_string_lossy().into_owned();
        let servers = self.servers()?;
        for (b, server) in &servers {
            let _ = server.run(&["unbind-key", "-a", "-T", "moa"]);
            server.run(&["source-file", &conf_text]).map_err(|_| {
                format!("the spike's setup couldn't be put back on the {b} brain's terminal server")
            })?;
            self.layout_apply(&spike, b)?;
        }
        Ok(Said::new(format!(
            "the spike's cockpit is up again in {}",
            plural(servers.len(), "brain", "brains")
        )))
    }

    /// The spike's `moactl layout apply` for brain `b`, with the brain's settings as the
    /// spike's `brain.sh` gives them, and nothing of the terminal this runs in.
    fn layout_apply(&self, spike: &Path, b: &BrainName) -> Result<(), String> {
        let default = *b == BrainName::default_brain();
        let home = self.paths.home();
        let db = self
            .brains
            .iter()
            .find(|at| &at.name == b)
            .and_then(|at| at.spike_db.clone())
            .unwrap_or_else(|| home.join(format!(".local/share/moa/{b}/brain.db")));
        let (name, server, scope) = if default {
            (
                String::new(),
                "moa".to_string(),
                spike.join("master-chat/private-scope.md"),
            )
        } else {
            (
                b.to_string(),
                format!("moa-{b}"),
                home.join(format!(".config/moa/{b}.md")),
            )
        };
        let mut cmd = Command::new(spike.join("moa-proto/moactl"));
        cmd.args(["layout", "apply"]);
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("MOA_") {
                cmd.env_remove(k);
            }
        }
        cmd.env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("MOA_BRAIN", name)
            .env("MOA_TMUX", server)
            .env("MOA_DB", &db)
            .env("MOA_SCOPE", scope);
        if let Some(dir) = self.paths.tmux_tmpdir() {
            cmd.env("TMUX_TMPDIR", dir);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let failed = || {
            format!(
                "the spike's cockpit couldn't be built for the {b} brain; run moa{} in a new \
                 terminal tab",
                if default {
                    String::new()
                } else {
                    format!(" {b}")
                }
            )
        };
        let mut child = Spawner.spawn(&mut cmd).map_err(|_| failed())?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) | Err(_) => return Err(failed()),
                Ok(None) if start.elapsed() >= WAIT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(failed());
                }
                Ok(None) => std::thread::sleep(POLL),
            }
        }
    }
}

/// Stops brain `b`'s moa if it runs, and waits for it to exit. `true`: it ran.
async fn stop_daemon(paths: &Paths, b: &BrainName) -> Result<bool, String> {
    let opts = ClientOptions {
        paths: paths.clone(),
        brain: b.clone(),
        client: "switch",
        caller: CallerInfo::default(),
        autostart: None,
        on_mismatch: OnMismatch::Accept,
        build: build_id().into(),
        upgrade_wait: UPGRADE_WAIT,
    };
    let mut client = match timeout(WAIT, Client::connect(opts)).await {
        Err(_) => return Err(format!("the {b} brain's moa didn't answer")),
        // Not reachable: the brain's lock, taken next, says whether one runs.
        Ok(Err(_)) => return Ok(false),
        Ok(Ok(client)) => client,
    };
    match client.shutdown().await {
        Ok(()) => Ok(true),
        Err(ClientError::NotRunning(_)) => Ok(false),
        Err(e) => Err(format!("the {b} brain's moa didn't stop: {e}")),
    }
}

/// Whether a pane's start command (as tmux prints it) is what step 4 left a console on.
fn is_idle(start: &str) -> bool {
    start.trim().trim_matches('"') == IDLE
}

/// One pane, as switch back reads it.
#[derive(Debug)]
struct PaneRow {
    pane: String,
    pid: u32,
    /// `<session name>\t<window name>`.
    place: String,
    /// `@moa_session`.
    session: String,
    view: String,
    panel: String,
    label: String,
    start: String,
}

const ROW_FORMAT: &str = "#{pane_id}\t#{pane_pid}\t#{session_name}\t#{window_name}\t#{@moa_session}\t#{@moa_view}\t#{@moa_panel}\t#{@moa_label}\t#{pane_start_command}";

impl PaneRow {
    fn session_name(&self) -> &str {
        self.place.split('\t').next().unwrap_or("")
    }

    fn window_name(&self) -> &str {
        self.place.split('\t').nth(1).unwrap_or("")
    }

    /// An agent: bound to a session (its tag, or moa's brain), or in the spot.
    fn is_agent(&self, bound: &[(String, Option<u32>)]) -> bool {
        !self.session.is_empty()
            || self.view == "agent"
            || self.panel == "agent"
            || bound
                .iter()
                .any(|(p, pid)| *p == self.pane && pid.is_none_or(|pid| pid == self.pid))
    }

    /// One of moa's panels: a view of moa's, and no agent.
    fn is_v1_panel(&self, bound: &[(String, Option<u32>)]) -> bool {
        self.view.parse::<View>().is_ok() && !self.is_agent(bound)
    }

    /// One of the spike's own panels (its console and empty spot too): the spike's `layout
    /// apply` takes care of them.
    fn is_spike_panel(&self) -> bool {
        !self.panel.is_empty() && self.panel != "agent"
    }

    /// The tab name an agent moved out of the cockpit gets: its title from its label, else
    /// its window's name, else `agent`.
    fn tab_name(&self) -> String {
        let label = self
            .label
            .trim_start_matches("● ")
            .trim_start_matches("⌨ ")
            .trim();
        let name = match (label, self.window_name()) {
            (l, _) if !l.is_empty() => l,
            (_, w) if !w.is_empty() && w != "moa" => w,
            _ => "agent",
        };
        name.chars().take(24).collect()
    }
}

/// Every pane of `b`'s server, or `None` when no server runs.
fn list_panes(server: &Server, b: &BrainName) -> Result<Option<Vec<PaneRow>>, String> {
    let listed = match server.run(&["list-panes", "-a", "-F", ROW_FORMAT]) {
        Ok(text) => text,
        Err(line) if no_server(&line) => return Ok(None),
        Err(_) => return Err(format!("the {b} brain's terminal server couldn't be read")),
    };
    Ok(Some(
        listed
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(9, '\t').collect();
                if f.len() < 9 {
                    return None;
                }
                Some(PaneRow {
                    pane: f[0].to_string(),
                    pid: f[1].parse().ok()?,
                    place: format!("{}\t{}", f[2], f[3]),
                    session: f[4].to_string(),
                    view: f[5].to_string(),
                    panel: f[6].to_string(),
                    label: f[7].to_string(),
                    start: f[8].to_string(),
                })
            })
            .collect(),
    ))
}

/// Whether a failed command's line says there is no server at all.
fn no_server(line: &str) -> bool {
    line.starts_with("no server running")
        || line.starts_with("error connecting to")
        || line.contains("No such file or directory")
        || line.contains("Connection refused")
}

/// Moves a pane to a tab of its own in the `moa` session (`break-pane -d`), named as moa
/// names an agent's tab, and takes moa's spot tags off it.
fn break_out(server: &Server, row: &PaneRow) -> Result<(), String> {
    let name = row.tab_name();
    server.run(&[
        "break-pane",
        "-d",
        "-s",
        &row.pane,
        "-t",
        "=moa:",
        "-n",
        &name,
    ])?;
    let _ = server.run(&["set", "-pu", "-t", &row.pane, "@moa_view"]);
    let _ = server.run(&["set", "-pu", "-t", &row.pane, "@moa_label"]);
    Ok(())
}

/// The panes moa's brain binds to its sessions (`pane_bindings`), each with its process:
/// agents, whatever their tags say. Read-only; none when the brain can't be read. (The
/// spike's recorded panes, `spike_panes`, have no process to tell an old pane id from a new
/// one; an agent among them is known by its tags, and an untagged pane is never closed.)
fn bound_panes(db: &Path) -> Vec<(String, Option<u32>)> {
    let Ok(store) = Store::open_read_only(db) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Ok(mut q) = store
        .conn()
        .prepare("SELECT pane_id, pane_pid FROM pane_bindings")
    {
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)));
        for (pane, pid) in rows.into_iter().flatten().flatten() {
            // A pid that can't be one matches no pane.
            out.push((pane, Some(u32::try_from(pid).unwrap_or(0))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(view: &str, panel: &str, session: &str) -> PaneRow {
        PaneRow {
            pane: "%3".into(),
            pid: 30,
            place: "moa\tmoa".into(),
            session: session.into(),
            view: view.into(),
            panel: panel.into(),
            label: String::new(),
            start: String::new(),
        }
    }

    /// Only a view of moa's, on a pane bound to nothing, is a panel switch back closes.
    #[test]
    fn only_moas_unbound_panels_are_panels() {
        let none: Vec<(String, Option<u32>)> = Vec::new();
        assert!(row("tree", "", "").is_v1_panel(&none));
        assert!(row("empty-slot", "", "").is_v1_panel(&none));
        assert!(!row("agent", "", "").is_v1_panel(&none));
        assert!(!row("tree", "", "s-1").is_v1_panel(&none));
        assert!(!row("", "tree", "").is_v1_panel(&none));
        assert!(!row("not-a-view", "", "").is_v1_panel(&none));
        let bound = vec![("%3".to_string(), Some(30))];
        assert!(!row("tree", "", "").is_v1_panel(&bound));
        // The same pane id with another process: not this pane any more.
        let stale = vec![("%3".to_string(), Some(31))];
        assert!(row("tree", "", "").is_v1_panel(&stale));
        assert!(row("", "agent", "").is_agent(&none));
        assert!(row("", "tree", "").is_spike_panel());
        assert!(!row("", "agent", "").is_spike_panel());
    }

    #[test]
    fn an_agents_tab_is_named_by_its_title() {
        let mut r = row("agent", "", "s-1");
        r.label = "● Lantern: fix the build".into();
        assert_eq!(r.tab_name(), "Lantern: fix the build");
        r.label = "● a title that is far longer than any tab".into();
        assert_eq!(r.tab_name().chars().count(), 24);
        r.label.clear();
        assert_eq!(r.tab_name(), "agent");
        r.place = "moa\tlamp".into();
        assert_eq!(r.tab_name(), "lamp");
    }

    #[test]
    fn a_stopped_console_is_known_by_its_command() {
        assert!(is_idle("\"sleep 2147483647\""));
        assert!(is_idle("sleep 2147483647"));
        assert!(!is_idle("sh -c 'printf hi; exec sleep 2147483647'"));
    }
}
