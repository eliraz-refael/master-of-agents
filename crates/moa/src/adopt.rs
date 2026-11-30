//! `moa adopt-spike` and `moa export-spike`: the offline tools that move a brain between the
//! spike's schema and v1's. Every message names files by file name only and never quotes a
//! record.

use std::fs::File;
use std::path::{Path, PathBuf};

use clap::Args;
use jiff::tz::TimeZone;
use moa_agents::claude::find_transcript;
use moa_core::UtcMs;
use moa_core::config::BrainName;
use moa_platform::{Paths, PathsError, canonical, ensure_private_dir, try_hold};
use moa_store::accounts::AccountMap;
use moa_store::export::{ExportEnv, ExportError, ExportReport, export_spike};
use moa_store::import::{
    IdSource, ImportEnv, ImportError, ImportReport, import_spike, recorded_zone,
};
use moa_store::{Store, StoreError, file_name_of, is_sidecar_name, sidecars};

#[derive(Args)]
pub struct AdoptArgs {
    /// The spike's brain.db
    #[arg(long)]
    from: PathBuf,
    /// Where to write the v1 brain. Without it, nothing is written.
    #[arg(long)]
    into: Option<PathBuf>,
    /// Names the brain; its session ids depend on it
    #[arg(long, default_value = "default")]
    brain: String,
    /// An agent account the spike used, NAME=STORE (repeatable)
    #[arg(long = "account", value_name = "NAME=STORE")]
    accounts: Vec<String>,
    /// Your time zone (IANA name or POSIX string); the default is this machine's
    #[arg(long)]
    tz: Option<String>,
    /// Show account names (for your own terminal only)
    #[arg(long)]
    names: bool,
    /// Print the report as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct ExportArgs {
    /// The v1 brain
    #[arg(long)]
    from: PathBuf,
    /// Where to write the spike's brain.db
    #[arg(long)]
    into: PathBuf,
    /// An agent account, NAME=STORE (repeatable)
    #[arg(long = "account", value_name = "NAME=STORE")]
    accounts: Vec<String>,
    /// Your time zone (IANA name or POSIX string); the default is this machine's
    #[arg(long)]
    tz: Option<String>,
    /// An account the spike's setup skipped (repeatable); the default comes from the import
    #[arg(long = "setup-skipped", value_name = "NAME")]
    setup_skipped: Vec<String>,
}

/// The zone to use, and the text the user gave for it (`None` for the system zone).
pub fn zone(tz: Option<&str>) -> Result<(TimeZone, Option<String>), String> {
    match tz {
        Some(s) => TimeZone::get(s)
            .or_else(|_| TimeZone::posix(s))
            .map(|z| (z, Some(s.to_string())))
            .map_err(|_| {
                "that isn't a time zone I know; pass --tz with a name like Europe/Paris".to_string()
            }),
        None => TimeZone::try_system()
            .map(|z| (z, None))
            .map_err(|_| "can't tell your time zone; pass --tz".to_string()),
    }
}

fn accounts(flags: &[String]) -> Result<AccountMap, String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("can't find your home folder")?);
    let mut map = AccountMap::new(home.clone());
    for flag in flags {
        let (name, store) =
            AccountMap::parse_flag(flag, &home).map_err(|e| format!("--account: {e}"))?;
        map = map.with(name, store);
    }
    Ok(map)
}

/// Refuses a target named like one of SQLite's own files.
fn refuse_sidecar_name(into: &Path) -> Result<(), String> {
    if is_sidecar_name(into) {
        return Err(format!(
            "{} is a name SQLite keeps for its own files; pick another",
            file_name_of(into)
        ));
    }
    Ok(())
}

/// Refuses a target that exists, has a leftover SQLite file beside it, or is named like one.
fn refuse_existing(into: &Path) -> Result<(), String> {
    refuse_sidecar_name(into)?;
    for p in std::iter::once(into.to_path_buf()).chain(sidecars(into)) {
        if p.symlink_metadata().is_ok() {
            return Err(format!(
                "{} already exists; moa never overwrites a brain",
                file_name_of(&p)
            ));
        }
    }
    Ok(())
}

fn refuse_same_file(from: &Path, into: &Path) -> Result<(), String> {
    // `into` doesn't exist yet, so canonicalise its folder.
    let parent = into
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (Ok(a), Ok(dir)) = (from.canonicalize(), parent.canonicalize()) else {
        return Ok(());
    };
    match into.file_name() {
        Some(n) if dir.join(n) == a => Err("the source and the target are the same file".into()),
        _ => Ok(()),
    }
}

/// The brain `path` is the database of (`<data>/moa/<b>/moa.db` under this environment's
/// folders), with the paths to look at it by. L8's tripwire (a test's home outside `/tmp`)
/// stops the tool; with no usable home, `path` is no brain's.
fn brain_db_of(path: &Path) -> Result<Option<(Paths, BrainName)>, String> {
    let paths = match Paths::from_env() {
        Ok(p) => p,
        Err(e @ PathsError::UnderTest) => return Err(e.to_string()),
        Err(_) => return Ok(None),
    };
    let name = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str());
    let Some(brain) = name.and_then(|n| BrainName::parse(n).ok()) else {
        return Ok(None);
    };
    Ok((canonical(path) == canonical(&paths.db(brain.as_str()))).then_some((paths, brain)))
}

/// D14, L12: takes the brain's lock when `db` is a brain's database, so its moa can't start
/// while an offline tool works on it; the `File` holds it until dropped. `None` when `db`
/// isn't a brain's, or when no moa may run there yet (the real home without the switch
/// flag, with no lock file). Busy: that brain's moa is running.
pub fn hold_brain(db: &Path) -> Result<Option<File>, String> {
    hold(brain_db_of(db)?.as_ref())
}

/// [`hold_brain`], for the brain [`brain_db_of`] found (`None`: no brain's).
fn hold(of: Option<&(Paths, BrainName)>) -> Result<Option<File>, String> {
    let Some((paths, brain)) = of else {
        return Ok(None);
    };
    let unusable =
        |e: &dyn std::fmt::Display| format!("the {brain} brain's lock couldn't be used: {e}");
    let allowed = paths.check_live().is_ok();
    if allowed {
        ensure_private_dir(&paths.run_dir()).map_err(|e| unusable(&e))?;
    }
    let file = match paths.open_lock(brain.as_str(), allowed) {
        Ok(f) => f,
        Err(e) if !allowed && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unusable(&e)),
    };
    match try_hold(file) {
        Ok(Some(held)) => Ok(Some(held)),
        Ok(None) => Err(running(brain)),
        Err(e) => Err(unusable(&e)),
    }
}

/// Takes `brain`'s lock for the switch (L6, step 3), making the run folder and the lock file
/// when they're missing: before the flag is up the real home has neither, and [`hold`] would
/// hold nothing. Busy: that brain's moa is running. The `File` holds it until dropped.
pub fn take_lock(paths: &Paths, brain: &BrainName) -> Result<File, String> {
    let unusable =
        |e: &dyn std::fmt::Display| format!("the {brain} brain's lock couldn't be used: {e}");
    ensure_private_dir(&paths.run_dir()).map_err(|e| unusable(&e))?;
    let file = paths
        .open_lock(brain.as_str(), true)
        .map_err(|e| unusable(&e))?;
    match try_hold(file) {
        Ok(Some(held)) => Ok(held),
        Ok(None) => Err(running(brain)),
        Err(e) => Err(unusable(&e)),
    }
}

/// What a tool that needs the brain's moa stopped says when it's running.
fn running(brain: &BrainName) -> String {
    format!("the {brain} brain's moa is running; stop it first with: moa shutdown --brain {brain}")
}

/// Refuses when a v1 moa holds `brain`'s lock, as [`hold_brain`] would, but makes no file
/// or folder: no lock file is no moa. The lock is let go at once.
pub fn refuse_running(paths: &Paths, brain: &BrainName) -> Result<(), String> {
    let unusable =
        |e: &dyn std::fmt::Display| format!("the {brain} brain's lock couldn't be used: {e}");
    let file = match paths.open_lock(brain.as_str(), false) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(unusable(&e)),
    };
    match try_hold(file) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(running(brain)),
        Err(e) => Err(unusable(&e)),
    }
}

/// Tests only (debug builds, or the `test-pause` feature for the flake's release-profile
/// tests; never the package): with `MOA_TEST_OFFLINE_PAUSE=<base>`, a run stops here, once
/// the brain's lock is held, until the test lets it go, so the test can act meanwhile.
///
/// The protocol (its test side is `tests/switch_rig/pause.rs`): two files that only grow.
/// This pause appends its own line, `<pid>`, to `<base>.paused` in one write, then reads the
/// file back: its number N is the place of its latest line, so no two pauses share one. It
/// goes once `<base>.released` has N lines. Nothing waits in the kernel on the other side,
/// so a release is never missed or taken by the wrong pause.
///
/// It never carries on past the pause without its release: with its test gone (its parent is
/// init, or changed since the pause began) or after ten minutes, it stops the run with an error, since going on
/// would act on a dead test's root.
pub(crate) fn pause_for_tests() {
    #[cfg(any(debug_assertions, feature = "test-pause"))]
    if let Some(base) = std::env::var_os("MOA_TEST_OFFLINE_PAUSE") {
        use std::io::Write as _;
        let at = |end: &str| {
            let mut p = base.clone();
            p.push(end);
            std::path::PathBuf::from(p)
        };
        let (paused, released) = (at(".paused"), at(".released"));
        let stop = |why: &str| -> ! {
            eprintln!("moa: the test pause {why}; stopping");
            std::process::exit(70)
        };
        let me = std::process::id().to_string();
        let parent = std::os::unix::process::parent_id();
        let line = format!("{me}\n");
        let wrote = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&paused)
            .and_then(|mut f| f.write(line.as_bytes()));
        if !matches!(wrote, Ok(n) if n == line.len()) {
            stop("couldn't be marked");
        }
        let text = std::fs::read_to_string(&paused).unwrap_or_default();
        let mine = text.lines().enumerate().filter(|(_, l)| *l == me).last();
        let Some(n) = mine.map(|(i, _)| i + 1) else {
            stop("lost its own line");
        };
        let lines = |p: &Path| std::fs::read_to_string(p).map_or(0, |t| t.lines().count());
        let start = std::time::Instant::now();
        while lines(&released) < n {
            // Gone: handed to init (pid 1), or to any other reaper since the pause began.
            let now = std::os::unix::process::parent_id();
            if now == 1 || now != parent {
                stop("has no test any more");
            }
            if start.elapsed() >= std::time::Duration::from_secs(600) {
                stop("waited ten minutes");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// D14: `--into` a brain's own database (`of`, from [`brain_db_of`]) makes the brain's folder
/// (private) when it's missing, but only where v1 is allowed to touch (a sandbox root, or the
/// real home with the switch flag). Any other folder isn't made.
fn make_brain_dir(of: Option<&(Paths, BrainName)>, into: &Path) -> Result<(), String> {
    let Some((paths, brain)) = of else {
        return Ok(());
    };
    let dir = paths.brain_dir(brain.as_str());
    if dir.exists() || paths.check_live().is_err() {
        return Ok(());
    }
    ensure_private_dir(&dir)
        .map_err(|_| format!("the folder for {} couldn't be created", file_name_of(into)))
}

pub fn store_err(e: StoreError) -> String {
    match e {
        StoreError::Missing(p) => format!("no brain at {}", file_name_of(&p)),
        other => other.to_string(),
    }
}

pub fn import_err(e: ImportError) -> String {
    match e {
        ImportError::SpikeMissing(p) => format!("no spike brain at {}", file_name_of(&p)),
        ImportError::Store(e) => store_err(e),
        other => other.to_string(),
    }
}

pub fn export_err(e: ExportError) -> String {
    match e {
        ExportError::Exists(p) => format!(
            "{} already exists; moa never overwrites a brain",
            file_name_of(&p)
        ),
        ExportError::Store(e) => store_err(e),
        other => other.to_string(),
    }
}

fn backups_for(db: &Path) -> PathBuf {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join("backups")
}

/// The wall clock now, as an import records it.
pub fn now() -> UtcMs {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    UtcMs(ms)
}

pub fn adopt(args: &AdoptArgs) -> Result<(), String> {
    let (tz, tz_spec) = zone(args.tz.as_deref())?;
    let accounts = accounts(&args.accounts)?;
    let env = ImportEnv {
        tz,
        tz_spec,
        now: now(),
        brain: args.brain.clone(),
        accounts,
        ids: IdSource::Derived,
        transcript: find_transcript,
    };
    let report = match &args.into {
        Some(into) => import_into(&args.from, into, env)?,
        None => {
            refuse_missing_spike(&args.from)?;
            // A dry run imports into a folder that is deleted when this block ends.
            let scratch =
                tempfile::tempdir().map_err(|e| format!("a file could not be used: {e}"))?;
            let db = scratch.path().join("moa.db");
            Store::open(&db, &backups_for(&db))
                .map_err(store_err)
                .and_then(|mut store| {
                    import_spike(&args.from, &mut store, &env).map_err(import_err)
                })?
        }
    };

    if args.json {
        println!("{}", report.to_json(args.names));
    } else {
        print!("{}", report.render_text(args.names));
    }
    if args.into.is_none() {
        eprintln!("dry run: nothing written");
    }
    Ok(())
}

fn refuse_missing_spike(from: &Path) -> Result<(), String> {
    if from.is_file() {
        Ok(())
    } else {
        Err(format!("no spike brain at {}", file_name_of(from)))
    }
}

/// Adopt's write path: imports the spike's brain at `from` into a new v1 brain at `into`,
/// holding the brain's lock (when `into` is a brain's database) from the first check to the
/// last write. Refuses a target that exists; anything that fails after `into` is claimed
/// removes it again.
pub fn import_into(from: &Path, into: &Path, env: ImportEnv) -> Result<ImportReport, String> {
    refuse_missing_spike(from)?;
    let brain = brain_db_of(into)?;
    let _lock = hold(brain.as_ref())?;
    import_locked(from, into, env, brain.as_ref())
}

/// [`import_into`], for a caller that already holds the brain's lock (`_held`, from
/// [`take_lock`]): the switch holds every brain's from before its flag to the end of its
/// import, so no moa an agent's `moactl` starts meanwhile can take one. It is neither taken
/// again nor let go here.
pub fn import_into_held(
    from: &Path,
    into: &Path,
    env: ImportEnv,
    _held: &File,
) -> Result<ImportReport, String> {
    refuse_missing_spike(from)?;
    let brain = brain_db_of(into)?;
    import_locked(from, into, env, brain.as_ref())
}

/// The import itself, with the lock held (or `into` no brain's).
fn import_locked(
    from: &Path,
    into: &Path,
    env: ImportEnv,
    brain: Option<&(Paths, BrainName)>,
) -> Result<ImportReport, String> {
    pause_for_tests();
    refuse_same_file(from, into)?;
    refuse_existing(into)?;
    make_brain_dir(brain, into)?;
    // Claim the target exclusively, then undo everything if anything after that fails.
    claim(into)?;
    let imported = Store::open(into, &backups_for(into))
        .map_err(store_err)
        .and_then(|mut store| import_spike(from, &mut store, &env).map_err(import_err));
    if imported.is_err() {
        remove_brain(into);
    }
    imported
}

/// Creates the target file, failing if anything is already there.
fn claim(into: &Path) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(into)
        .map(drop)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!(
                "{} already exists; moa never overwrites a brain",
                file_name_of(into)
            ),
            std::io::ErrorKind::NotFound => {
                format!("the folder for {} doesn't exist", file_name_of(into))
            }
            _ => "a file could not be created".to_string(),
        })
}

/// Removes a brain this run just created, with the files SQLite keeps beside it.
pub fn remove_brain(db: &Path) {
    for p in std::iter::once(db.to_path_buf()).chain(sidecars(db)) {
        let _ = std::fs::remove_file(p);
    }
}

pub fn export(args: &ExportArgs) -> Result<(), String> {
    let given = args.tz.as_deref().map(|s| zone(Some(s))).transpose()?;
    let accounts = accounts(&args.accounts)?;
    if !args.from.is_file() {
        return Err(format!("no v1 brain at {}", file_name_of(&args.from)));
    }
    refuse_same_file(&args.from, &args.into)?;
    let _lock = hold_brain(&args.from)?;
    pause_for_tests();
    let skipped = (!args.setup_skipped.is_empty()).then(|| args.setup_skipped.clone());
    let report =
        export_locked(&args.from, &args.into, accounts, given, skipped).map_err(|e| match e {
            ExportFailed::Export(e) => export_err(e),
            ExportFailed::Other(line) => line,
        })?;
    print!("{}", report.render_text());
    Ok(())
}

/// Why an export stopped: the export's own error, as `export_spike` says it, or a line.
#[derive(Debug)]
pub enum ExportFailed {
    Export(ExportError),
    Other(String),
}

/// [`export`]'s work, for a caller that holds the brain's lock already (`moa switch back`
/// holds every brain's from its moa's stop to the flag's removal): the v1 brain `from`
/// written for the spike at `into`, in the zone the import recorded (else `given`, else
/// this machine's), its accounts named through `accounts`.
pub fn export_held(
    from: &Path,
    into: &Path,
    accounts: AccountMap,
    given: Option<(TimeZone, Option<String>)>,
    _held: &File,
) -> Result<ExportReport, ExportFailed> {
    export_locked(from, into, accounts, given, None)
}

fn export_locked(
    from: &Path,
    into: &Path,
    accounts: AccountMap,
    given: Option<(TimeZone, Option<String>)>,
    setup_skipped: Option<Vec<String>>,
) -> Result<ExportReport, ExportFailed> {
    // An existing target is `export_spike`'s to refuse (`ExportError::Exists`).
    refuse_sidecar_name(into).map_err(ExportFailed::Other)?;
    let store = Store::open_read_only(from).map_err(|e| {
        ExportFailed::Other(match e {
            StoreError::NotABrain => format!("{} isn't a moa brain", file_name_of(from)),
            other => store_err(other),
        })
    })?;
    // The spike's times are read in the zone the import used; only a missing record falls
    // back to this machine's zone.
    let recorded = recorded_zone(&store);
    let tz = match given {
        Some((tz, spec)) => {
            let label = tz.iana_name().map(str::to_owned).or(spec);
            if recorded.is_some_and(|r| Some(r) != label) {
                eprintln!("note: exporting with a different time zone than the import used");
            }
            tz
        }
        None => match recorded.as_deref().map(|r| zone(Some(r))) {
            Some(Ok((tz, _))) => tz,
            Some(Err(_)) => {
                eprintln!(
                    "note: the time zone the import used isn't known here; using this machine's"
                );
                zone(None).map_err(ExportFailed::Other)?.0
            }
            None => zone(None).map_err(ExportFailed::Other)?.0,
        },
    };
    let env = ExportEnv {
        tz,
        accounts,
        setup_skipped,
    };
    export_spike(&store, into, &env).map_err(ExportFailed::Export)
}
