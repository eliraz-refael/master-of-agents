//! `moa switch`'s nine steps (L6, spec §9 "The switch"), each logged as `step N/9: …`.
//!
//! The first five undo themselves when one of them fails: what each did is kept in
//! [`Record`], and undone in reverse, the failed step first (it may have got part-way).
//! Steps 6 to 9 change the spike's terminal servers and start moa, which only `moa switch
//! back` takes down again: their failure says so and stops. Step 2 only looks: it refuses
//! when moa or the agents are mid-turn, and nothing but the backups has been made.
//!
//! What the switch never does: write a spike DB (step 1 copies them with `VACUUM INTO`, the
//! import reads a snapshot of each), end an agent's pane (step 7 ends only the spike's own
//! panels, by the pane ids step 1 saw, untied to any session), or delete a backup.

use std::cell::RefCell;
use std::fs;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moa_agents::claude::find_transcript;
use moa_client::{Client, ClientOptions, OnMismatch, UPGRADE_WAIT};
use moa_core::config::{BrainName, Config};
use moa_core::folders::tilde;
use moa_core::op::Op;
use moa_core::state::CallerInfo;
use moa_platform::fs::write_if_changed;
use moa_platform::{Paths, build_id, ensure_private_dir, service};
use moa_store::accounts::AccountMap;
use moa_store::import::{IdSource, ImportEnv, ImportReport, immutable_uri, snapshot_spike};
use moa_store::{Store, file_name_of, sidecars};
use rusqlite::{Connection, OpenFlags};
use tokio::time::timeout;

use super::Plan;
use super::log::SwitchLog;
use super::marks;
use super::progress::{self, Console, Moved, Panel, Progress, State};
use super::spike_tmux::{self, PanesSnapshot, Server, busy_console, cleanup_cmds, spike_panels};
use crate::adopt;

/// What a stopped console's pane runs until moa's daemon takes it over: nothing.
pub const IDLE: &str = "sleep 2147483647";

/// The pane option step 4 keeps a stopped spike console's own command in (as tmux prints it,
/// `#{pane_start_command}`), beside `switch/<stamp>/console-<b>.cmd`: what `moa switch
/// back` starts it again with.
pub const START_OPTION: &str = "@moa_switch_start";

/// What a progress file that can't be written before the flag stops the switch with.
const PROGRESS_UNSAVED: &str = "the switch's progress couldn't be saved";

/// How long step 6 waits for a daemon the service manager starts before starting it itself.
const SERVICE_WAIT: Duration = Duration::from_secs(10);

/// How long a step waits for a daemon to answer one call.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// How long a connect may take: a start, or an upgrade's wait, then the hello.
const CONNECT_WAIT: Duration = UPGRADE_WAIT.saturating_add(ANSWER_WAIT);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Backups,
    Quiesce,
    Flag,
    StopConsole,
    Import,
    Daemons,
    Layout,
    Thread,
    Verify,
}

/// What a step's undo did: a line to say (empty: nothing to say) and whether all of it was
/// put back (`false`: something is left for `moa switch back`), or nothing it can undo
/// itself, so `moa switch back` does it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    Done(String, bool),
    SwitchBack,
}

/// Everything the steps work from and keep: the plan, the spike servers as step 1 saw them,
/// and what each step did, for its undo.
pub struct SwitchCtx {
    pub paths: Paths,
    pub plan: Plan,
    pub tmux: PathBuf,
    /// When the switch started (UTC, `YYYYMMDDTHHMMSSZ`): names its backups.
    pub stamp: String,
    pub log: SwitchLog,
    pub snapshots: Vec<PanesSnapshot>,
    pub record: Record,
}

/// What the steps did that an undo takes back, as they did it.
#[derive(Default)]
pub struct Record {
    /// Step 1: the backup folder, which is never removed.
    backups: Option<PathBuf>,
    /// Step 2 refused: nothing but the backups was made.
    refused: bool,
    /// Steps 3 to 5: every brain's lock, held from before the flag to the end of the import,
    /// so no moa an agent's forwarded `moactl` starts can take a brain meanwhile. Let go at
    /// the start of step 6, or by step 3's undo.
    locks: RefCell<Vec<(BrainName, File)>>,
    /// Step 3: moa.toml is the switch's (`written`), and the old one is at `bak`.
    toml_written: bool,
    toml_bak: Option<PathBuf>,
    flag_written: bool,
    /// Step 4: each console stopped: its brain, pane and the command it ran; and where that
    /// command is kept.
    stopped: Vec<(BrainName, String, String)>,
    consoles: Vec<Console>,
    /// Step 5: each old v1 file moved aside, `(from, to)`; each brain imported, with its
    /// report; the brain folders the import made; the scope file copied, and the one it
    /// replaced.
    set_aside: Vec<(PathBuf, PathBuf)>,
    imported: Vec<(BrainName, PathBuf, ImportReport)>,
    made_dirs: Vec<PathBuf>,
    scope: Option<PathBuf>,
    /// The copy went through whole.
    scope_copied: bool,
    scope_bak: Option<PathBuf>,
}

impl SwitchCtx {
    /// Writes where the switch is to `switch/<stamp>/progress`. Before the flag is written a
    /// write that fails is the step's failure (`Err`): the switch stops and undoes itself,
    /// leaving only the backups, rather than go on without a record for `moa switch back`.
    /// Once the flag is up, stopping would leave more half-state than going on, so it says so
    /// and goes on.
    fn save(&self, state: State, step: u8) -> Result<(), String> {
        let Some(dir) = &self.record.backups else {
            return Ok(());
        };
        let r = &self.record;
        let p = Progress {
            stamp: self.stamp.clone(),
            state,
            step,
            imported: r.imported.iter().map(|(b, ..)| b.to_string()).collect(),
            set_aside: r
                .set_aside
                .iter()
                .map(|(from, to)| Moved {
                    from: from.clone(),
                    to: to.clone(),
                })
                .collect(),
            toml_bak: r.toml_bak.clone(),
            scope_bak: r.scope_bak.clone(),
            consoles: r.consoles.clone(),
            panels: self
                .snapshots
                .iter()
                .flat_map(|snap| {
                    spike_panels(snap).into_iter().map(|pane| Panel {
                        brain: snap.brain.to_string(),
                        pane,
                    })
                })
                .collect(),
            back: None,
            scope_copy: r.scope.clone(),
        };
        match progress::save(dir, &p) {
            Ok(()) => Ok(()),
            Err(_) if !self.record.flag_written => Err(PROGRESS_UNSAVED.into()),
            Err(_) => {
                self.log
                    .line("  the switch's progress couldn't be saved; it goes on");
                Ok(())
            }
        }
    }

    /// The lock held for `brain` (steps 3 to 5), if it is.
    fn held(&self, brain: &BrainName) -> bool {
        self.record.locks.borrow().iter().any(|(b, _)| b == brain)
    }

    /// Lets go of every brain's lock.
    fn let_go(&self) {
        self.record.locks.borrow_mut().clear();
    }
}

/// A step that went: its line, and the lines under it.
pub struct Said {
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

/// Why a step stopped.
pub enum Stop {
    /// Something went wrong.
    Failed(String),
    /// Step 2's check: not now (one line each).
    Refused(Vec<String>),
}

impl From<String> for Stop {
    fn from(line: String) -> Stop {
        Stop::Failed(line)
    }
}

impl Step {
    pub const ALL: [Step; 9] = [
        Step::Backups,
        Step::Quiesce,
        Step::Flag,
        Step::StopConsole,
        Step::Import,
        Step::Daemons,
        Step::Layout,
        Step::Thread,
        Step::Verify,
    ];

    pub fn n(&self) -> u8 {
        match self {
            Step::Backups => 1,
            Step::Quiesce => 2,
            Step::Flag => 3,
            Step::StopConsole => 4,
            Step::Import => 5,
            Step::Daemons => 6,
            Step::Layout => 7,
            Step::Thread => 8,
            Step::Verify => 9,
        }
    }

    pub fn run(&self, ctx: &mut SwitchCtx) -> Result<Said, Stop> {
        match self {
            Step::Backups => backups(ctx),
            Step::Quiesce => quiesce(ctx),
            Step::Flag => flag(ctx).map_err(Stop::from),
            Step::StopConsole => stop_console(ctx).map_err(Stop::from),
            Step::Import => import(ctx).map_err(Stop::from),
            Step::Daemons => daemons(ctx).map_err(Stop::from),
            Step::Layout => layout(ctx).map_err(Stop::from),
            Step::Thread => Ok(thread(ctx)),
            Step::Verify => verify(ctx).map_err(Stop::from),
        }
    }

    /// Takes back what this step did (as far as it got), from `ctx.record`; steps 6 to 9
    /// leave it to `moa switch back`. Run it once: a second run of step 4's would start the
    /// spike's console over again. (Steps 3 and 5 remove only files that still hold what the
    /// switch wrote.)
    pub fn undo(&self, ctx: &SwitchCtx) -> Undo {
        match self {
            Step::Backups => Undo::Done(
                match &ctx.record.backups {
                    Some(dir) if ctx.record.refused => format!(
                        "the backups in {}/ are only copies, and nothing else was changed: you can \
                     remove them",
                        tilde(&dir.to_string_lossy(), ctx.paths.home())
                    ),
                    Some(dir) => format!(
                        "the backups stay in {}/",
                        tilde(&dir.to_string_lossy(), ctx.paths.home())
                    ),
                    None => String::new(),
                },
                true,
            ),
            Step::Quiesce => Undo::Done(String::new(), true),
            Step::Flag => {
                let (line, ok) = undo_flag(ctx);
                Undo::Done(line, ok)
            }
            Step::StopConsole => {
                let (line, ok) = undo_stop_console(ctx);
                Undo::Done(line, ok)
            }
            Step::Import => {
                let (line, ok) = undo_import(ctx);
                Undo::Done(line, ok)
            }
            Step::Daemons | Step::Layout | Step::Thread | Step::Verify => Undo::SwitchBack,
        }
    }
}

/// Runs the nine steps in order. The first that stops says why; then steps 1–5 are undone
/// (that one first), or `moa switch back` is pointed to. `Err` is the closing line.
pub fn run_all(ctx: &mut SwitchCtx) -> Result<(), String> {
    for (i, step) in Step::ALL.iter().enumerate() {
        let n = step.n();
        let ran = ctx
            .save(State::Running, n)
            .map_err(Stop::Failed)
            .and_then(|()| step.run(ctx));
        let stop = match ran {
            Ok(said) => {
                ctx.log.line(&format!("step {n}/9: {}", said.line));
                for d in &said.details {
                    ctx.log.line(&format!("  {d}"));
                }
                continue;
            }
            Err(stop) => stop,
        };
        match stop {
            Stop::Failed(line) => ctx.log.line(&format!("step {n}/9 failed: {line}")),
            Stop::Refused(lines) => {
                ctx.record.refused = true;
                for line in lines {
                    ctx.log.line(&format!("step {n}/9: {line}"));
                }
            }
        }
        // Each undo runs once: the failed step's first (it may have got part-way), then the
        // ones before it, last to first.
        let Undo::Done(line, ok) = step.undo(ctx) else {
            ctx.log.line("moa switch back undoes it");
            let _ = ctx.save(State::Stopped, n);
            let closing = format!("the switch stopped at step {n}/9; moa switch back undoes it");
            ctx.log.file_only(&closing);
            return Err(closing);
        };
        say_undone(ctx, *step, &line);
        let mut all = ok;
        for earlier in Step::ALL[..i].iter().rev() {
            if let Undo::Done(line, ok) = earlier.undo(ctx) {
                say_undone(ctx, *earlier, &line);
                all &= ok;
            }
        }
        if !all {
            // Something couldn't be put back: the switch is `moa switch back`'s to finish, and
            // a new switch refuses until it has.
            let _ = ctx.save(State::Stopped, n);
            let closing = format!(
                "the switch stopped at step {n}/9 and couldn't put everything back; moa switch \
                 back puts back the rest"
            );
            ctx.log.file_only(&closing);
            return Err(closing);
        }
        // Unsaved past step 2, it reads "running": the next switch refuses, the safe side.
        let _ = ctx.save(State::Undone, n);
        if n <= 2 {
            // Nothing was changed but the backups: no switch to remember.
            progress::clear(&ctx.paths, &ctx.stamp);
        }
        let closing = "the switch was undone; the spike runs as before";
        ctx.log.file_only(closing);
        return Err(closing.into());
    }
    let _ = ctx.save(State::Done, 9);
    Ok(())
}

fn say_undone(ctx: &SwitchCtx, step: Step, line: &str) {
    if !line.is_empty() {
        ctx.log
            .line(&format!("undo of step {}/9: {line}", step.n()));
    }
}

// --- step 1 ---------------------------------------------------------------------------

/// Copies each spike DB (`VACUUM INTO`), its `layouts.json`, the brains' `.env` and scope
/// files and each account store's `settings.json` to `switch/<stamp>/`, and lists every
/// pane of each spike server.
fn backups(ctx: &mut SwitchCtx) -> Result<Said, Stop> {
    let home = ctx.paths.home().to_path_buf();
    let dir = ctx.paths.data_dir().join("switch").join(&ctx.stamp);
    if dir.symlink_metadata().is_ok() {
        return Err(Stop::Failed(
            "a backup of this second is there already; try again".into(),
        ));
    }
    ensure_private_dir(&dir).map_err(|e| format!("the backup folder couldn't be made: {e}"))?;
    ctx.record.backups = Some(dir.clone());
    // The progress first, then the pointer to it: `current` never names a folder without.
    ctx.save(State::Running, 1)?;
    progress::point(&ctx.paths, &ctx.stamp).map_err(|_| PROGRESS_UNSAVED.to_string())?;
    for at in &ctx.plan.brains {
        let b = &at.name;
        snapshot_spike(&at.db, &dir.join(format!("{b}.brain.db"))).map_err(|e| {
            format!(
                "the {b} brain couldn't be backed up: {}",
                adopt::import_err(e)
            )
        })?;
    }
    let mut copies = vec![(
        ctx.paths.config_dir().join("layouts.json"),
        "layouts.json".to_string(),
    )];
    for at in &ctx.plan.brains {
        copies.push((at.env_file.clone(), format!("{}.env", at.name)));
        copies.push((at.scope.clone(), format!("{}.scope.md", at.name)));
    }
    for a in &ctx.plan.proposal.accounts {
        copies.push((
            a.store.join("settings.json"),
            format!("{}.settings.json", a.name),
        ));
    }
    for (from, name) in copies {
        if from.is_file() {
            fs::copy(&from, dir.join(&name))
                .map_err(|_| format!("{name} couldn't be backed up"))?;
        }
    }
    let mut snapshots = Vec::new();
    for at in &ctx.plan.brains {
        let server = Server::of(&ctx.paths, &at.name, &ctx.tmux)?;
        snapshots.push(spike_tmux::snapshot(&server, &at.name)?);
    }
    ctx.snapshots = snapshots;
    // The panels seen, for a switch back this run's memory doesn't reach.
    ctx.save(State::Running, 1)?;
    let running = ctx.snapshots.iter().filter(|s| s.running()).count();
    Ok(Said::new(format!(
        "backed up the spike's brains and settings in {}/",
        tilde(&dir.to_string_lossy(), &home)
    ))
    .with(vec![format!(
        "{} {} and {running} of the spike's terminal servers seen",
        ctx.plan.brains.len(),
        if ctx.plan.brains.len() == 1 {
            "brain"
        } else {
            "brains"
        },
    )]))
}

// --- step 2 ---------------------------------------------------------------------------

/// How many asks between agents are in flight (pending, sent or received) in a spike DB:
/// read from step 1's backup, which nothing writes, without a lock or a file beside it.
pub fn in_flight_asks(db: &Path) -> rusqlite::Result<usize> {
    let c = Connection::open_with_flags(
        immutable_uri(db),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let n: i64 = c.query_row(
        "SELECT count(*) FROM asks WHERE status IN ('pending', 'sent', 'received')",
        [],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(0))
}

/// Call 13: once, and never waiting or writing: no spike console mid-turn, no ask between
/// agents in flight.
fn quiesce(ctx: &mut SwitchCtx) -> Result<Said, Stop> {
    let mut refused = Vec::new();
    let mut busy = false;
    for snap in &ctx.snapshots {
        let server = Server::of(&ctx.paths, &snap.brain, &ctx.tmux)?;
        for console in snap.consoles() {
            let screen = server
                .run(&["capture-pane", "-p", "-t", &console.pane])
                .map_err(|_| format!("the {} brain's console couldn't be read", snap.brain))?;
            busy |= busy_console(&screen);
        }
    }
    if busy {
        refused.push("moa is in the middle of a turn; try again when it's done".to_string());
    }
    let dir = ctx.record.backups.clone().unwrap_or_default();
    let mut asks = 0;
    for at in &ctx.plan.brains {
        asks += in_flight_asks(&dir.join(format!("{}.brain.db", at.name)))
            .map_err(|_| format!("the {} brain's asks couldn't be read", at.name))?;
    }
    match asks {
        0 => {}
        1 => refused
            .push("1 ask between agents is still waiting; try again when it's answered".into()),
        n => refused.push(format!(
            "{n} asks between agents are still waiting; try again when they're answered"
        )),
    }
    if refused.is_empty() {
        Ok(Said::new("moa is between turns and no ask is waiting"))
    } else {
        Err(Stop::Refused(refused))
    }
}

// --- step 3 ---------------------------------------------------------------------------

/// Writes moa.toml (an old one moved to `moa.toml.bak-<stamp>`), then the flag: from here a
/// hook the spike forwards spools to the right brain (call 8).
fn flag(ctx: &mut SwitchCtx) -> Result<Said, String> {
    // Every brain's lock before the flag: from the flag on, an agent's `moactl` reaches v1
    // and would start its moa (L6, call 14's window); that moa now finds its brain held.
    for at in &ctx.plan.brains {
        let lock = adopt::take_lock(&ctx.paths, &at.name)?;
        ctx.record.locks.borrow_mut().push((at.name.clone(), lock));
    }
    let paths = &ctx.paths;
    let text = ctx.plan.proposal.to_toml();
    Config::parse(&text, paths.home())
        .map_err(|e| format!("the moa.toml it would write doesn't load: {e}"))?;
    let file = paths.config_file();
    fs::create_dir_all(paths.config_dir()).map_err(|_| "the config folder couldn't be made")?;
    let mut details = Vec::new();
    if file.symlink_metadata().is_ok() {
        let bak = paths
            .config_dir()
            .join(format!("moa.toml.bak-{}", ctx.stamp));
        fs::rename(&file, &bak).map_err(|_| "the old moa.toml couldn't be moved aside")?;
        details.push(format!("the old moa.toml is moa.toml.bak-{}", ctx.stamp));
        ctx.record.toml_bak = Some(bak);
        ctx.save(State::Running, 3)?;
    }
    ctx.record.toml_written = true;
    write_if_changed(&file, &text).map_err(|_| "moa.toml couldn't be written")?;
    ensure_private_dir(&paths.state_dir())
        .map_err(|e| format!("moa's state folder couldn't be made: {e}"))?;
    ctx.record.flag_written = true;
    let line = format!("{}\n", ctx.plan.exe.display());
    write_if_changed(&paths.live_flag(), &line).map_err(|_| "the flag couldn't be written")?;
    Ok(Said::new("wrote moa.toml and the switch flag").with(details))
}

fn undo_flag(ctx: &SwitchCtx) -> (String, bool) {
    let r = &ctx.record;
    let mut said = Vec::new();
    let mut ok = true;
    let gone = |p: &Path| match fs::remove_file(p) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if r.flag_written {
        let flag = ctx.paths.live_flag();
        if gone(&flag) {
            said.push("removed the switch flag".to_string());
        } else {
            said.push(format!(
                "the switch flag couldn't be removed: remove {} yourself",
                tilde(&flag.to_string_lossy(), ctx.paths.home())
            ));
            ok = false;
        }
        if let Some((line, kept)) = keep_spools(ctx) {
            said.push(line);
            ok &= kept;
        }
    }
    if r.toml_written {
        let file = ctx.paths.config_file();
        // Only the switch's own text goes: a moa.toml put back (or edited) since stays.
        let ours = fs::read_to_string(&file).ok() == Some(ctx.plan.proposal.to_toml());
        if file.symlink_metadata().is_ok() && !ours {
            said.push("moa.toml was changed meanwhile, so it stays".into());
        } else if !gone(&file) {
            said.push("moa.toml couldn't be removed".into());
            ok = false;
        } else if let Some(bak) = &r.toml_bak {
            match fs::rename(bak, &file) {
                Ok(()) => said.push("put the old moa.toml back".into()),
                Err(_) => {
                    said.push(format!(
                        "the old moa.toml couldn't be put back; it is {}",
                        tilde(&bak.to_string_lossy(), ctx.paths.home())
                    ));
                    ok = false;
                }
            }
        } else {
            said.push("removed moa.toml".into());
        }
    } else if let Some(bak) = &r.toml_bak {
        // Moved aside, the new one never written.
        if fs::rename(bak, ctx.paths.config_file()).is_ok() {
            said.push("put the old moa.toml back".into());
        } else {
            said.push(format!(
                "the old moa.toml couldn't be put back; it is {}",
                tilde(&bak.to_string_lossy(), ctx.paths.home())
            ));
            ok = false;
        }
    }
    // Once the flag is gone: no v1 moa may start in the real home from here.
    ctx.let_go();
    (said.join("; "), ok)
}

/// What the spike's hooks spooled for v1 while the flag was up: kept with the backups, so no
/// later switch drains these stale events into its brains.
fn keep_spools(ctx: &SwitchCtx) -> Option<(String, bool)> {
    let dir = ctx.record.backups.as_ref()?;
    let mut kept = 0;
    let mut left = Vec::new();
    for at in &ctx.plan.brains {
        let spool = ctx.paths.spool(at.name.as_str());
        if spool.symlink_metadata().is_err() {
            continue;
        }
        match fs::rename(&spool, dir.join(format!("{}.spool.jsonl", at.name))) {
            Ok(()) => kept += 1,
            Err(_) => left.push(tilde(&spool.to_string_lossy(), ctx.paths.home())),
        }
    }
    let kept_in = tilde(&dir.to_string_lossy(), ctx.paths.home());
    match (kept, left.is_empty()) {
        (0, true) => None,
        (_, true) => Some((
            format!("the hooks that came meanwhile are kept in {kept_in}/"),
            true,
        )),
        (_, false) => Some((
            format!(
                "the hooks that came meanwhile are kept in {kept_in}/, but {} couldn't be \
                 moved there; moa switch back puts back the rest",
                left.join(" and ")
            ),
            false,
        )),
    }
}

// --- step 4 ---------------------------------------------------------------------------

/// Stops the spike's moa: each `@moa_panel console` pane runs nothing from here, so the
/// spike's console takes no turn and writes no spike DB.
fn stop_console(ctx: &mut SwitchCtx) -> Result<Said, String> {
    let mut stopped = 0;
    for snap in &ctx.snapshots {
        let server = Server::of(&ctx.paths, &snap.brain, &ctx.tmux)?;
        for console in snap.consoles() {
            let failed = || {
                format!(
                    "the {} brain's spike console couldn't be stopped",
                    snap.brain
                )
            };
            let start = server
                .listed(
                    &["display-message", "-p", "-t", &console.pane],
                    "#{pane_start_command}",
                )
                .map_err(|_| failed())?
                .join("\n");
            // Without its command the undo couldn't start it again: a respawn with none runs
            // the last one given, the stop's own.
            if start.trim().is_empty() {
                return Err(failed());
            }
            // Kept before the stop, on disk and on the pane, for a switch back that this
            // run's memory doesn't reach (a Ctrl-C, a failure at step 6 or later).
            let dir = ctx.record.backups.clone().unwrap_or_default();
            let file = dir.join(format!(
                "console-{}-{}.cmd",
                snap.brain,
                console.pane.trim_start_matches('%')
            ));
            write_if_changed(&file, &start).map_err(|_| failed())?;
            server
                .run(&["set", "-p", "-t", &console.pane, START_OPTION, &start])
                .map_err(|_| failed())?;
            ctx.record.consoles.push(Console {
                brain: snap.brain.to_string(),
                pane: console.pane.clone(),
                file,
            });
            ctx.save(State::Running, 4)?;
            server
                .run(&["respawn-pane", "-k", "-t", &console.pane, IDLE])
                .map_err(|_| failed())?;
            ctx.record
                .stopped
                .push((snap.brain.clone(), console.pane.clone(), start));
            stopped += 1;
        }
    }
    Ok(Said::new(match stopped {
        0 => "the spike's moa wasn't running".to_string(),
        1 => "stopped the spike's moa".to_string(),
        n => format!("stopped the spike's moa in {n} brains"),
    }))
}

fn undo_stop_console(ctx: &SwitchCtx) -> (String, bool) {
    // A console whose command was kept but whose stop failed: still running its own
    // command, so nothing of the switch's is left on it.
    for c in &ctx.record.consoles {
        let stopped = ctx
            .record
            .stopped
            .iter()
            .any(|(b, pane, _)| b.as_str() == c.brain && *pane == c.pane);
        if stopped {
            continue;
        }
        if let Ok(brain) = BrainName::parse(&c.brain)
            && let Ok(server) = Server::of(&ctx.paths, &brain, &ctx.tmux)
        {
            let _ = server.run(&["set", "-pu", "-t", &c.pane, START_OPTION]);
        }
        let _ = fs::remove_file(&c.file);
    }
    let mut failed = Vec::new();
    for (brain, pane, start) in &ctx.record.stopped {
        let again = Server::of(&ctx.paths, brain, &ctx.tmux).and_then(|s| {
            s.respawn_as_started(pane, start)?;
            // Running its own command again: nothing left for a switch back to restore.
            let _ = s.run(&["set", "-pu", "-t", pane, START_OPTION]);
            Ok(())
        });
        if again.is_err() {
            failed.push(format!(
                "the {brain} brain's spike console couldn't be started again; run moa{} in a \
                 new terminal tab",
                if *brain == BrainName::default_brain() {
                    String::new()
                } else {
                    format!(" {brain}")
                }
            ));
        }
    }
    match (ctx.record.stopped.is_empty(), failed.is_empty()) {
        (true, _) => (String::new(), true),
        (false, true) => ("started the spike's moa again".into(), true),
        (false, false) => (failed.join("; "), false),
    }
}

// --- step 5 ---------------------------------------------------------------------------

/// The accounts the import resolves the spike's strings with: the moa.toml's, numbered as
/// the proposal numbers them.
fn account_map(plan: &Plan, config: &Config, home: &Path) -> AccountMap {
    AccountMap::from_config(config, home).with_numbering(plan.proposal.numbered())
}

/// Imports each brain while holding its lock (adopt's import), an old v1 DB moved aside
/// first (call 20); then copies the default brain's scope file (call 19).
fn import(ctx: &mut SwitchCtx) -> Result<Said, String> {
    let home = ctx.paths.home().to_path_buf();
    let mut details = Vec::new();
    let config = Config::parse(&ctx.plan.proposal.to_toml(), &home)
        .map_err(|e| format!("the moa.toml it would write doesn't load: {e}"))?;
    for at in ctx.plan.brains.clone() {
        let b = at.name.as_str();
        let db = ctx.paths.db(b);
        set_aside(ctx, &at.name, &db)?;
        let dir = ctx.paths.brain_dir(b);
        let made = dir.symlink_metadata().is_err();
        let (tz, tz_spec) = ctx.plan.tz.clone();
        let env = ImportEnv {
            tz,
            tz_spec,
            now: adopt::now(),
            brain: b.to_string(),
            accounts: account_map(&ctx.plan, &config, &home),
            ids: IdSource::Derived,
            transcript: find_transcript,
        };
        let imported = {
            let locks = ctx.record.locks.borrow();
            match locks.iter().find(|(name, _)| name == &at.name) {
                Some((_, held)) => adopt::import_into_held(&at.db, &db, env, held),
                None => Err(format!("the {b} brain's lock isn't held")),
            }
        };
        if made && dir.is_dir() {
            ctx.record.made_dirs.push(dir);
        }
        let report = imported.map_err(|e| format!("the {b} brain couldn't be imported: {e}"))?;
        let sessions = sessions_imported(&report);
        details.push(format!(
            "the {b} brain: {sessions} {}",
            if sessions == 1 { "session" } else { "sessions" }
        ));
        ctx.record.imported.push((at.name.clone(), db, report));
        ctx.save(State::Running, 5)?;
    }
    if let Some(at) = ctx
        .plan
        .brains
        .iter()
        .find(|a| a.name == BrainName::default_brain())
        && at.scope.is_file()
    {
        let to = ctx.paths.config_dir().join("default.md");
        let copy = |to: &Path| fs::copy(&at.scope, to).map(drop);
        let same = fs::read(&to).ok() == fs::read(&at.scope).ok();
        if !same {
            if to.symlink_metadata().is_ok() {
                let bak = ctx
                    .paths
                    .config_dir()
                    .join(format!("default.md.bak-{}", ctx.stamp));
                fs::rename(&to, &bak).map_err(|_| "default.md couldn't be moved aside")?;
                ctx.record.scope_bak = Some(bak);
                ctx.save(State::Running, 5)?;
            }
            ctx.record.scope = Some(to.clone());
            // Recorded before it's made, for a switch back this run's memory doesn't reach.
            ctx.save(State::Running, 5)?;
            copy(&to).map_err(|_| "the default brain's scope file couldn't be copied")?;
            ctx.record.scope_copied = true;
            details.push(
                "the default brain's scope file is copied to ~/.config/moa/default.md".into(),
            );
        }
    }
    let n = ctx.record.imported.len();
    Ok(Said::new(format!(
        "imported {n} {}",
        if n == 1 { "brain" } else { "brains" }
    ))
    .with(details))
}

/// Call 20: an old v1 DB of this brain (a switch back left it) and the files beside it go to
/// `backups/pre-switch-<stamp>.db`, under the brain's lock.
fn set_aside(ctx: &mut SwitchCtx, b: &BrainName, db: &Path) -> Result<(), String> {
    let files: Vec<PathBuf> = std::iter::once(db.to_path_buf())
        .chain(sidecars(db))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect();
    if files.is_empty() {
        return Ok(());
    }
    // Under the brain's lock, held since step 3.
    if !ctx.held(b) {
        return Err(format!("the {b} brain's lock isn't held"));
    }
    let backups = ctx.paths.backups(b.as_str());
    ensure_private_dir(&backups)
        .map_err(|e| format!("the {b} brain's backup folder couldn't be made: {e}"))?;
    let to = backups.join(format!("pre-switch-{}.db", ctx.stamp));
    let ends = ["", "-wal", "-shm", "-journal"];
    let moves: Vec<(PathBuf, PathBuf, &str)> = std::iter::once(db.to_path_buf())
        .chain(sidecars(db))
        .zip(ends)
        .filter(|(from, _)| from.symlink_metadata().is_ok())
        .map(|(from, end)| {
            let mut target = to.clone().into_os_string();
            target.push(end);
            (from, PathBuf::from(target), end)
        })
        .collect();
    if moves
        .iter()
        .any(|(_, target, _)| target.symlink_metadata().is_ok())
    {
        return Err(format!("the {b} brain's old moa.db can't be moved aside"));
    }
    // Before anything moves: which files are this brain's, by inode (a rename keeps it), so
    // a switch back after a cut here knows them, wherever each one is; and every move in the
    // progress.
    let dir = ctx
        .record
        .backups
        .clone()
        .ok_or_else(|| format!("the {b} brain's old moa.db can't be moved aside"))?;
    let ends: Vec<&str> = moves.iter().map(|(_, _, end)| *end).collect();
    marks::write(&marks::set_aside(&dir, b.as_str()), &marks::ids(db, &ends))
        .map_err(|_| format!("the {b} brain's old moa.db couldn't be moved aside"))?;
    for (from, target, _) in &moves {
        ctx.record.set_aside.push((from.clone(), target.clone()));
    }
    ctx.save(State::Running, 5)?;
    for (from, target, _) in &moves {
        fs::rename(from, target)
            .map_err(|_| format!("the {b} brain's old moa.db couldn't be moved aside"))?;
    }
    Ok(())
}

fn sessions_imported(report: &ImportReport) -> usize {
    report
        .tables
        .iter()
        .find(|t| t.table == "sessions")
        .map_or(0, |t| t.imported)
}

fn undo_import(ctx: &SwitchCtx) -> (String, bool) {
    let r = &ctx.record;
    let mut said = Vec::new();
    let mut ok = true;
    if let Some(copy) = &r.scope {
        // Only the switch's own copy goes, and the one it replaced comes back in its place.
        let spike_scope = ctx
            .plan
            .brains
            .iter()
            .find(|a| a.name == BrainName::default_brain())
            .and_then(|a| fs::read(&a.scope).ok());
        // A copy cut short is the switch's too: the file was made by it.
        let ours = !r.scope_copied || fs::read(copy).ok().is_some_and(|c| Some(c) == spike_scope);
        if ours {
            let _ = fs::remove_file(copy);
        }
        if let Some(bak) = &r.scope_bak
            && copy.symlink_metadata().is_err()
            && fs::rename(bak, copy).is_err()
        {
            said.push(format!(
                "the old default.md couldn't be put back; it is {}",
                tilde(&bak.to_string_lossy(), ctx.paths.home())
            ));
            ok = false;
        }
    }
    let mut removed = 0;
    // Every brain is held from step 3 to here (step 3's undo lets them go after this one):
    // an imported DB is removed only under its brain's lock.
    for (brain, db, _) in r.imported.iter().rev() {
        let locks = r.locks.borrow();
        let Some((_, held)) = locks.iter().find(|(b, _)| b == brain) else {
            said.push(format!(
                "the {brain} brain's new moa.db stays, as its lock isn't held; it is {}",
                tilde(&db.to_string_lossy(), ctx.paths.home())
            ));
            ok = false;
            continue;
        };
        match remove_held(db, held) {
            Ok(()) => removed += 1,
            Err(left) => {
                said.push(format!(
                    "the {brain} brain's new moa.db couldn't be removed: {} is left",
                    tilde(&left.to_string_lossy(), ctx.paths.home())
                ));
                ok = false;
            }
        }
    }
    for dir in r.made_dirs.iter().rev() {
        // Only what the import left in it, and only if that's all: never a file of anyone's.
        let _ = fs::remove_dir(dir.join("backups"));
        let _ = fs::remove_dir(dir);
    }
    // The files beside the DB first (they were recorded after it), the DB last. One whose
    // move never happened (recorded before it) has nothing aside.
    let mut back = 0;
    for (from, to) in r.set_aside.iter().rev() {
        if to.symlink_metadata().is_err() {
            continue;
        }
        let in_way = from.symlink_metadata().is_ok();
        if !in_way && fs::rename(to, from).is_ok() {
            back += 1;
            continue;
        }
        ok = false;
        let at = tilde(&to.to_string_lossy(), ctx.paths.home());
        said.push(if in_way {
            format!(
                "the old {} couldn't be put back: {} is in the way; it is {at}",
                file_name_of(from),
                tilde(&from.to_string_lossy(), ctx.paths.home())
            )
        } else {
            format!(
                "the old {} couldn't be put back; it is {at}",
                file_name_of(from)
            )
        });
    }
    if removed > 0 {
        said.insert(0, "removed the imported brains".into());
    }
    if back > 0 {
        said.push("put the old moa.db back".into());
    }
    (said.join("; "), ok)
}

/// Removes an imported brain's DB and the files SQLite keeps beside it, under its brain's
/// lock (`_held`). `Err`: the first file that couldn't be removed.
fn remove_held(db: &Path, _held: &File) -> Result<(), PathBuf> {
    for p in std::iter::once(db.to_path_buf()).chain(sidecars(db)) {
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(p),
        }
    }
    Ok(())
}

// --- steps 6 to 9: moa's daemons ------------------------------------------------------

fn options(ctx: &SwitchCtx, brain: &BrainName, autostart: bool) -> ClientOptions {
    ClientOptions {
        paths: ctx.paths.clone(),
        brain: brain.clone(),
        client: "switch",
        caller: CallerInfo::default(),
        autostart: autostart.then(|| ctx.plan.exe.clone()),
        on_mismatch: if autostart {
            OnMismatch::Restart
        } else {
            OnMismatch::Accept
        },
        build: build_id().into(),
        upgrade_wait: UPGRADE_WAIT,
    }
}

async fn connect(ctx: &SwitchCtx, brain: &BrainName, autostart: bool) -> Result<Client, String> {
    let log = ctx.paths.log(brain.as_str());
    let shown = tilde(&log.to_string_lossy(), ctx.paths.home());
    timeout(
        CONNECT_WAIT,
        Client::connect(options(ctx, brain, autostart)),
    )
    .await
    .map_err(|_| format!("the {brain} brain's moa didn't answer; see its log ({shown})"))?
    .map_err(|e| format!("the {brain} brain's moa: {e}"))
}

/// `op` on `client`, within [`ANSWER_WAIT`].
async fn call(client: &mut Client, brain: &BrainName, op: Op) -> Result<serde_json::Value, String> {
    timeout(ANSWER_WAIT, client.call(op))
        .await
        .map_err(|_| format!("the {brain} brain's moa didn't answer"))?
        .map(|done| done.data)
        .map_err(|e| format!("the {brain} brain's moa: {e}"))
}

/// The spike's folder as its servers may name it: as found, through the home it is under,
/// and as the spike's own `tmux.conf` spells it (`$HOME/private/master-of-agents/spike`).
pub(crate) fn spike_spellings(spike: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out = vec![spike.to_path_buf()];
    if let Ok(real_home) = fs::canonicalize(home)
        && let Ok(rest) = spike.strip_prefix(&real_home)
    {
        out.push(home.join(rest));
    }
    out.push(home.join("private/master-of-agents/spike"));
    out.dedup();
    out
}

/// Step 6: takes the spike's hooks and keys off its servers (call 15), registers each
/// brain's service and starts its daemon, then asks it to link its terminal server: the
/// daemon drains its spool, adopts the spike's server and reconciles.
fn daemons(ctx: &mut SwitchCtx) -> Result<Said, String> {
    let spellings = spike_spellings(&ctx.plan.home.spike, ctx.paths.home());
    for snap in ctx.snapshots.iter().filter(|s| s.running()) {
        let b = &snap.brain;
        let server = Server::of(&ctx.paths, b, &ctx.tmux)?;
        let failed =
            || format!("the spike's setup couldn't be taken off the {b} brain's terminal server");
        let hooks = server.run(&["show-hooks", "-g"]).map_err(|_| failed())?;
        let keys = server.run(&["list-keys"]).map_err(|_| failed())?;
        let env = server
            .run(&["show-environment", "-g"])
            .map_err(|_| failed())?;
        // What the spike's launcher left in the environment (brain.sh's, and the `MOA_`
        // variables of the brain's `.env`) is kept before it goes, for `moa switch back`. The
        // first record stands: a run after one that took off only some of it would keep
        // only what was left.
        let dir = progress::switch_dir(&ctx.paths).join(&ctx.stamp);
        let names: Vec<String> = ctx
            .plan
            .brains
            .iter()
            .find(|at| &at.name == b)
            .and_then(|at| spike_tmux::brain_env_text(&dir, b.as_str(), &at.env_file))
            .and_then(|text| spike_tmux::env_file_vars(&text).ok())
            .into_iter()
            .flatten()
            .map(|(name, _)| name)
            .collect();
        let vars = spike_tmux::spike_env(&env, &names);
        let file = spike_tmux::env_record(&dir, b.as_str());
        if !vars.is_empty() && !file.exists() {
            write_if_changed(&file, &spike_tmux::env_record_text(&vars)).map_err(|_| failed())?;
        }
        for cmd in cleanup_cmds(&spellings, &hooks, &keys, &env, &names) {
            let args: Vec<&str> = cmd.iter().map(String::as_str).collect();
            server.run(&args).map_err(|_| failed())?;
        }
    }
    // From here moa runs: its daemons take their brains (a moa an agent's `moactl` tried to
    // start meanwhile found it held and stopped).
    ctx.let_go();
    let mut registered = Vec::new();
    for at in &ctx.plan.brains {
        let b = at.name.as_str();
        let outcome = service::install_and_start(&ctx.paths, b, &ctx.plan.exe)
            .map_err(|e| format!("the {b} brain's moa couldn't be set to start at login: {e}"))?;
        if outcome.registered {
            registered.push(at.name.clone());
        }
    }
    let tmux = ctx.tmux.clone();
    let rt = crate::ctl::runtime()?;
    let mut linked = 0;
    let mut started_here = Vec::new();
    for at in &ctx.plan.brains {
        let b = &at.name;
        let had_server = ctx.snapshots.iter().any(|s| &s.brain == b && s.running());
        let log = ctx.paths.log(b.as_str());
        let running = rt.block_on(async {
            // A registered service starts the daemon: wait for that one, so the manager's is
            // the one that runs. Only if it doesn't come does the switch start it.
            let managed = if registered.contains(b) {
                Client::connect_started(options(ctx, b, false), SERVICE_WAIT)
                    .await
                    .ok()
            } else {
                None
            };
            let mut client = match managed {
                Some(c) => c,
                None => {
                    if registered.contains(b) {
                        started_here.push(b.clone());
                    }
                    connect(ctx, b, true).await?
                }
            };
            crate::front::ensure(&mut client, &tmux, &log).await
        })?;
        if had_server && !running {
            return Err(format!(
                "the {b} brain's moa didn't take over the spike's terminal server; see its log \
                 ({})",
                tilde(&log.to_string_lossy(), ctx.paths.home())
            ));
        }
        linked += usize::from(running);
    }
    let n = ctx.plan.brains.len();
    let mut details = vec![format!(
        "{linked} of the spike's terminal servers are moa's now"
    )];
    if !registered.is_empty() {
        details.push(format!("{} set to start at login", registered.len()));
    }
    for b in started_here {
        details.push(format!(
            "the {b} brain's service didn't start its moa within {} s, so the switch did",
            SERVICE_WAIT.as_secs()
        ));
    }
    Ok(Said::new(format!(
        "moa runs for {n} {}",
        if n == 1 { "brain" } else { "brains" }
    ))
    .with(details))
}

/// Step 7 (call 16): moa builds its cockpit, then the spike's panels step 1 saw are ended:
/// matched by pane id, still tagged `@moa_panel`, and bound to no session of moa's.
fn layout(ctx: &mut SwitchCtx) -> Result<Said, String> {
    let rt = crate::ctl::runtime()?;
    let mut ended = 0;
    for snap in ctx.snapshots.iter().filter(|s| s.running()) {
        let b = &snap.brain;
        rt.block_on(async {
            let mut client = connect(ctx, b, false).await?;
            call(&mut client, b, Op::LayoutApply { name: None }).await
        })
        .map_err(|e| format!("moa's cockpit couldn't be built: {e}"))?;
        let server = Server::of(&ctx.paths, b, &ctx.tmux)?;
        // Read whole: a line cut before its session would close a pane that has one.
        let now = server
            .listed(
                &["list-panes", "-a", "-F"],
                "#{pane_id}\t#{@moa_panel}\t#{@moa_session}",
            )
            .map_err(|_| format!("the {b} brain's terminal server couldn't be read"))?;
        let ends: Vec<&str> = now
            .iter()
            .filter_map(|l| {
                let mut it = l.splitn(3, '\t');
                let (pane, panel, session) = (it.next()?, it.next()?, it.next().unwrap_or(""));
                let panel_still = !panel.is_empty() && panel != "agent";
                (panel_still && session.is_empty()).then_some(pane)
            })
            .collect();
        for pane in spike_panels(snap) {
            if ends.contains(&pane.as_str()) {
                server
                    .run(&["kill-pane", "-t", &pane])
                    .map_err(|_| format!("the spike's panel {pane} couldn't be closed"))?;
                ended += 1;
            }
        }
    }
    Ok(
        Said::new("moa's cockpit is up")
            .with(vec![format!("{ended} of the spike's panels closed")]),
    )
}

/// Step 8 (call 17): whether today's imported thread goes on at moa's next turn, from the
/// `moa_threads` rows of the brain's moa account. Starts no agent; a brain it can't read
/// starts a new thread, and the switch goes on.
fn thread(ctx: &mut SwitchCtx) -> Said {
    let today = jiff::Timestamp::now()
        .to_zoned(ctx.plan.tz.0.clone())
        .date()
        .to_string();
    let details = ctx
        .plan
        .proposal
        .brains
        .iter()
        .map(|b| {
            let db = ctx.paths.db(b.name.as_str());
            let found = Store::open_read_only(&db).ok().and_then(|store| {
                store
                    .conn()
                    .query_row(
                        "SELECT count(*) FROM moa_threads WHERE account = ?1 AND day = ?2",
                        [b.moa_account.as_str(), today.as_str()],
                        |r| r.get::<_, i64>(0),
                    )
                    .ok()
            });
            match found {
                Some(n) if n > 0 => format!(
                    "the {} brain: today's thread goes on at moa's next turn",
                    b.name
                ),
                _ => format!(
                    "the {} brain: moa starts a new thread at its next turn",
                    b.name
                ),
            }
        })
        .collect();
    Said::new("moa's own agent starts at its next turn").with(details)
}

/// Step 9 (call 18): every agent pane step 1 saw is there with the same process; moa lists
/// every session the import brought; and moa's terminal link answers through its mailbox.
fn verify(ctx: &mut SwitchCtx) -> Result<Said, String> {
    let rt = crate::ctl::runtime()?;
    let tmux = ctx.tmux.clone();
    for snap in ctx.snapshots.iter().filter(|s| s.running()) {
        let b = &snap.brain;
        let server = Server::of(&ctx.paths, b, &ctx.tmux)?;
        let now = server
            .listed(&["list-panes", "-a", "-F"], "#{pane_id}\t#{pane_pid}")
            .map_err(|_| format!("the {b} brain's terminal server couldn't be read"))?;
        for agent in snap.agents() {
            let same = format!("{}\t{}", agent.pane, agent.pid);
            if !now.contains(&same) {
                return Err(format!(
                    "the agent in pane {} of the {b} brain isn't where it was",
                    agent.pane
                ));
            }
        }
    }
    for (b, _, report) in &ctx.record.imported {
        let log = ctx.paths.log(b.as_str());
        let had_server = ctx.snapshots.iter().any(|s| &s.brain == b && s.running());
        let (listed, running) = rt.block_on(async {
            let mut client = connect(ctx, b, false).await?;
            let ls = call(&mut client, b, Op::SessionLs { all: true }).await?;
            let running = crate::front::ensure(&mut client, &tmux, &log).await?;
            // Only sessions count: an untracked tab's row is no imported session.
            let sessions = ls.as_array().map_or(0, |rows| {
                rows.iter().filter(|r| r.get("untracked").is_none()).count()
            });
            Ok::<_, String>((sessions, running))
        })?;
        let want = sessions_imported(report);
        if listed < want {
            return Err(format!(
                "moa lists {listed} of the {b} brain's sessions; the import brought {want}"
            ));
        }
        if had_server && !running {
            return Err(format!("the {b} brain's moa lost its terminal server"));
        }
    }
    Ok(
        Said::new("every agent is where it was, and moa lists every session").with(vec![
            "the next agent turn updates its state; watch for it".into(),
        ]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A switch's context with nothing to switch, its backups in `root`'s `switch/<stamp>/`.
    fn bare_ctx(root: &Path) -> SwitchCtx {
        use super::super::spike::SpikeHome;
        use super::super::toml::Proposal;
        let paths = Paths::with_root(root);
        let stamp = "20261129T000000Z".to_string();
        let dir = progress::switch_dir(&paths).join(&stamp);
        ensure_private_dir(&dir).unwrap();
        SwitchCtx {
            log: SwitchLog::open(&paths),
            plan: Plan {
                home: SpikeHome {
                    spike: root.join("spike"),
                    home: root.to_path_buf(),
                },
                brains: Vec::new(),
                proposal: Proposal {
                    brains: Vec::new(),
                    accounts: Vec::new(),
                    skipped: Vec::new(),
                },
                exe: root.join("bin/moa"),
                tz: (jiff::tz::TimeZone::UTC, None),
            },
            paths,
            tmux: PathBuf::from("/nonexistent/tmux"),
            stamp,
            snapshots: Vec::new(),
            record: Record {
                backups: Some(dir),
                ..Record::default()
            },
        }
    }

    /// Before the flag a progress file that can't be written is a step's failure; once the
    /// flag is up the switch says so and goes on.
    #[test]
    fn an_unsaved_progress_stops_the_switch_only_before_the_flag() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let mut ctx = bare_ctx(root.path());
        assert_eq!(ctx.save(State::Running, 2), Ok(()));
        let dir = ctx.record.backups.clone().unwrap();
        assert!(dir.join("progress").is_file());

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let before_flag = ctx.save(State::Running, 3);
        ctx.record.flag_written = true;
        let after_flag = ctx.save(State::Running, 4);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(before_flag, Err(PROGRESS_UNSAVED.to_string()));
        assert_eq!(after_flag, Ok(()));
        // The one written before the folder was closed is still the last.
        let p: Progress =
            serde_json::from_str(&fs::read_to_string(dir.join("progress")).unwrap()).unwrap();
        assert_eq!(p.step, 2);
    }

    #[test]
    fn the_steps_are_numbered_in_order() {
        let ns: Vec<u8> = Step::ALL.iter().map(Step::n).collect();
        assert_eq!(ns, (1..=9).collect::<Vec<u8>>());
    }

    #[test]
    fn the_spike_is_named_as_its_servers_may_spell_it() {
        let home = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(home.path()).unwrap();
        let spike = real.join("private/master-of-agents/spike");
        let got = spike_spellings(&spike, home.path());
        assert!(got.contains(&spike));
        assert!(got.contains(&home.path().join("private/master-of-agents/spike")));
        assert!(got.len() <= 3);
    }

    /// Step 2 reads the asks in flight from a backup without leaving a file beside it.
    #[test]
    fn asks_in_flight_are_counted_without_a_trace() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("b #1?.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(moa_store::spike::SCHEMA_SQL).unwrap();
        for status in [
            "pending", "sent", "received", "answered", "failed", "dropped",
        ] {
            c.execute(
                "INSERT INTO asks (to_sid, text, status) VALUES ('moa', 'x', ?1)",
                [status],
            )
            .unwrap();
        }
        c.execute_batch("PRAGMA journal_mode = DELETE").unwrap();
        drop(c);
        assert_eq!(in_flight_asks(&db).unwrap(), 3);
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }
}
