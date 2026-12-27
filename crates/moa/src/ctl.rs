//! `moactl <verb>` (also `moa <verb>`), `moa status`, `moa shutdown` and `moa upgrade`: the
//! command line's side of a brain's daemon. Every failure is one plain line on stderr and exit 1.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use moa_client::{Client, ClientError, ClientOptions, OnMismatch, UPGRADE_WAIT, Upgraded, own_exe};
use moa_core::config::{BrainName, Config, caller_store};
use moa_core::live::DisplayState;
use moa_core::op::{Done, Op};
use moa_core::publish::word;
use moa_core::route::{Route, route};
use moa_core::state::CallerInfo;
use moa_daemon::{DaemonError, load_config};
use moa_platform::{Paths, build_id, canonical};
use moa_proto::cli::{Moactl, VerbCtx, VerbError};

#[derive(Args)]
pub struct BrainArgs {
    /// Which brain; the default is the one this folder and account belong to.
    #[arg(long)]
    pub(crate) brain: Option<String>,
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    brain: BrainArgs,
    /// Print the daemon's whole status as JSON.
    #[arg(long)]
    json: bool,
}

/// Where this command was typed, as the environment and the folder say.
pub(crate) struct Here {
    pub(crate) paths: Paths,
    /// The folder, as the system says it ([`Here::folder`] is its canonical form).
    cwd: PathBuf,
}

impl Here {
    pub(crate) fn new() -> Result<Here, String> {
        let paths = Paths::from_env().map_err(|e| e.to_string())?;
        let cwd = std::env::current_dir().map_err(|_| "can't tell which folder this is")?;
        Ok(Here { paths, cwd })
    }

    /// The folder this command was typed in, canonical.
    pub(crate) fn folder(&self) -> PathBuf {
        canonical(&self.cwd)
    }

    fn caller(&self) -> CallerInfo {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        CallerInfo {
            moa_session: var("MOA_SESSION"),
            claude_session: var("CLAUDE_CODE_SESSION_ID"),
            cwd: Some(self.folder()),
            codex_thread: var("CODEX_THREAD_ID"),
        }
    }

    /// The config, for commands that only read: not gated by the switch flag (L8).
    pub(crate) fn read_config(&self) -> Result<Config, String> {
        load_config(&self.paths).map_err(|e| e.to_string())
    }

    pub(crate) fn config(&self) -> Result<Config, String> {
        self.paths.check_live().map_err(|e| e.to_string())?;
        load_config(&self.paths).map_err(|e| e.to_string())
    }

    pub(crate) fn options(&self, brain: BrainName) -> ClientOptions {
        ClientOptions {
            paths: self.paths.clone(),
            brain,
            client: "moactl",
            caller: self.caller(),
            autostart: None,
            on_mismatch: OnMismatch::Accept,
            build: build_id().into(),
            upgrade_wait: UPGRADE_WAIT,
        }
    }
}

/// A brain name from `source` (`MOA_BRAIN`, `--brain`), worded for where it came from.
fn named(source: &str, value: &str) -> Result<BrainName, String> {
    BrainName::parse(value).map_err(|e| {
        let line = e.to_string();
        format!(
            "{source}: {}",
            line.strip_prefix("moa.toml: ").unwrap_or(&line)
        )
    })
}

/// The brain a command goes to: `flag` (`--brain`), else `MOA_BRAIN`, else where this folder
/// and account route to. `writes` is whether the command changes the brain.
pub(crate) fn pick_brain(
    here: &Here,
    config: &Config,
    flag: Option<&str>,
    writes: bool,
) -> Result<BrainName, String> {
    pick_brain_for(here, config, flag, writes, &canonical(&here.cwd))
}

/// [`pick_brain`], routing by `folder` (canonical) instead of the one the command was typed
/// in.
fn pick_brain_for(
    here: &Here,
    config: &Config,
    flag: Option<&str>,
    writes: bool,
    folder: &Path,
) -> Result<BrainName, String> {
    let env = std::env::var("MOA_BRAIN").ok().filter(|v| !v.is_empty());
    let brain = match (flag, env) {
        (Some(v), _) => named("--brain", v)?,
        (None, Some(v)) => named("MOA_BRAIN", &v)?,
        (None, None) => {
            let home = here.paths.home();
            let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
            let store = caller_store(claude_dir.as_deref(), home);
            let account = config.account_for_store(&canonical(&store));
            if writes && config.refuses_unlisted(account) {
                return Err(format!(
                    "{} isn't an account in moa.toml, so moa won't save anything from it; \
                     add it under [accounts] or set MOA_BRAIN",
                    moa_core::folders::tilde(&store.to_string_lossy(), home)
                ));
            }
            match route(config, account, folder, None) {
                Route::Brain(b) => b,
                Route::NotAvailable => return Err("moa isn't available here".into()),
            }
        }
    };
    if config.brain(&brain).is_none() {
        return Err(DaemonError::NoSuchBrain(brain, here.paths.config_file()).to_string());
    }
    Ok(brain)
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start: {e}"))
}

pub(crate) fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(line) => {
            eprintln!("{line}");
            ExitCode::from(1)
        }
    }
}

/// `moactl <verb>`.
pub fn run(m: Moactl) -> ExitCode {
    finish(verb(&m))
}

fn verb(m: &Moactl) -> Result<(), String> {
    let here = Here::new()?;
    let ctx = VerbCtx {
        cwd: Some(here.cwd.clone()),
        home: here.paths.home().to_path_buf(),
    };
    let mut op = m.verb.to_op(&ctx).map_err(|e: VerbError| e.to_string())?;
    // A terminal opens in a folder that is there, named as the system spells it.
    if let Op::TermOpen { path, .. } = &mut op {
        if !path.is_dir() {
            return Err(format!("no folder {}", path.display()));
        }
        *path = canonical(path);
    }
    let config = here.config()?;
    // `open`, and a worktree of a folder, go where the folder belongs, unless MOA_BRAIN says
    // otherwise.
    let brain = match &mut op {
        Op::SessionOpen { path, .. } => {
            // Routed before the folder is made: a refused `open` leaves nothing behind.
            let brain = pick_brain_for(&here, &config, None, true, &canonical(path))?;
            *path = open_folder(path, m.json)?;
            brain
        }
        Op::WorktreeNew {
            folder: Some(folder),
            ..
        } => {
            *folder = canonical(folder);
            pick_brain_for(&here, &config, None, true, folder)?
        }
        op => pick_brain(&here, &config, None, op.writes())?,
    };
    let done = send(&here, brain, op)?;
    if m.json {
        println!("{}", done.data);
    } else {
        println!("{}", done.text);
    }
    Ok(())
}

/// Runs `op` on `brain`'s daemon, starting it first, or upgrading it when its program is
/// now this build (L1).
pub(crate) fn send(here: &Here, brain: BrainName, op: Op) -> Result<Done, String> {
    let exe = own_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let mut opts = here.options(brain);
    opts.autostart = Some(exe);
    opts.on_mismatch = OnMismatch::Restart;
    runtime()?.block_on(async {
        let mut client = Client::connect(opts).await.map_err(|e| e.to_string())?;
        client.call(op).await.map_err(|e| e.to_string())
    })
}

/// `op` on the brain `flag` (`--brain`) or the usual routing picks.
pub(crate) fn send_routed(flag: Option<&str>, op: Op) -> Result<Done, String> {
    let here = Here::new()?;
    let config = here.config()?;
    let brain = pick_brain(&here, &config, flag, op.writes())?;
    send(&here, brain, op)
}

/// `open`'s folder: made when it's missing, as the spike did, then in its canonical form.
/// With `--json`, stdout holds only the reply's JSON, so the note goes to stderr.
fn open_folder(path: &Path, json: bool) -> Result<PathBuf, String> {
    if !path.is_dir() {
        std::fs::create_dir_all(path).map_err(|e| format!("can't make {}: {e}", path.display()))?;
        let note = format!("created {}", path.display());
        if json {
            eprintln!("{note}");
        } else {
            println!("{note}");
        }
    }
    Ok(canonical(path))
}

/// `moa status`. The terminal server's version and pid are in `--json` only.
pub fn status(args: &StatusArgs) -> ExitCode {
    let json = args.json;
    finish(running(
        &args.brain,
        false,
        false,
        |brain, client| async move {
            let mut client = client;
            let s = client.status().await.map_err(|e| e.to_string())?;
            if json {
                let text = serde_json::to_string(&s).map_err(|e| e.to_string())?;
                println!("{text}");
                return Ok(());
            }
            for line in status_lines(&brain, &s) {
                println!("{line}");
            }
            Ok(())
        },
    ))
}

/// The lines `moa status` prints, less `--json`.
fn status_lines(brain: &impl std::fmt::Display, s: &moa_proto::StatusOk) -> Vec<String> {
    let mut lines = vec![
        format!(
            "moa {brain}: running, build {}, pid {}, {} launches",
            s.build, s.pid, s.launches
        ),
        format!("you are: {}", s.caller),
    ];
    let live: Vec<String> = DisplayState::ALL
        .iter()
        .filter_map(|d| {
            let w = word(*d);
            let n = s.sessions.get(&w).copied().unwrap_or(0);
            (n > 0).then(|| format!("{w} {n}"))
        })
        .collect();
    lines.push(match live.is_empty() {
        true => "sessions: none".to_string(),
        false => format!("sessions: {}", live.join(", ")),
    });
    let terminal = if s.tmux.is_some() {
        "connected"
    } else {
        "not connected"
    };
    lines.push(format!("terminal: {terminal}"));
    // While an upgrade waits, what it waits for.
    lines.extend(s.upgrade.as_ref().map(|u| format!("upgrade: {u}")));
    lines
}

/// `moa shutdown`.
pub fn shutdown(args: &BrainArgs) -> ExitCode {
    finish(running(args, true, false, |brain, client| async move {
        let mut client = client;
        client.shutdown().await.map_err(|e| e.to_string())?;
        println!("moa {brain}: stopped");
        Ok(())
    }))
}

/// `moa upgrade`: the daemon upgrades in place into the build its program now has, once moa
/// is between turns, keeping its pid. A daemon from before live updates stops instead, and
/// the next command starts the new build. When the installed build is the one already running,
/// it says the daemon restarted on the same build and that no newer build is installed.
pub fn upgrade(args: &BrainArgs) -> ExitCode {
    finish(running(args, false, false, |brain, client| async move {
        let mut client = client;
        let old = client.hello().build.clone();
        let asked = client.ask_upgrade(false).await.map_err(|e| e.to_string())?;
        let Some(ok) = asked else {
            client.shutdown().await.map_err(|e| e.to_string())?;
            println!("moa {brain}: stopped; the next moa command starts the new build");
            return Ok(());
        };
        if !ok.upgrading {
            return Err(format!("moa {brain} didn't upgrade"));
        }
        let back = client
            .await_upgrade(ok.waiting_for_moa, UPGRADE_WAIT)
            .await
            .map_err(|e| match e {
                // `moa upgrade` starts nothing: running it again would find nothing to upgrade.
                ClientError::UpgradeStopped => {
                    format!("moa {brain} stopped while upgrading; run moa to start it again")
                }
                e => e.to_string(),
            })?;
        let (new, in_place) = match back {
            Upgraded::InPlace(new) => (new, true),
            Upgraded::Restarted(new) => (new, false),
        };
        println!(
            "{}",
            upgraded_line(&brain, &old, &new.hello().build, build_id(), in_place)
        );
        Ok(())
    }))
}

/// What `moa upgrade` prints once the daemon is back, `old` and `new` being the builds before
/// and after and `mine` this moa's. A daemon back on the build it had found nothing newer in
/// its program; when that isn't this moa's build, its program is another install's, and the
/// line says so rather than that no newer build is installed.
fn upgraded_line(
    brain: &impl std::fmt::Display,
    old: &str,
    new: &str,
    mine: &str,
    in_place: bool,
) -> String {
    let same = || match new == mine {
        true => format!("restarted on the same build ({old}); no newer build is installed"),
        false => format!(
            "restarted on the same build ({old}); the daemon runs a different install than this moa ({mine})"
        ),
    };
    match (old == new, in_place) {
        (false, true) => format!("moa upgraded ({old} → {new})"),
        (false, false) => {
            format!("moa {brain} restarted instead of upgrading in place ({old} → {new})")
        }
        (true, true) => format!("moa {}", same()),
        (true, false) => format!("moa {brain} {}", same()),
    }
}

/// Prints this program's build, as a daemon asks a new program before it upgrades into it.
pub fn print_build_id() -> ExitCode {
    println!("{}", build_id());
    ExitCode::SUCCESS
}

/// Connects to the brain's daemon without starting one and runs `then` on it. Both callers
/// are allowed on a mismatched build. When nothing is running that is an error, unless
/// `fine_if_stopped` (`shutdown`: it is already what was asked), which just says so.
/// `writes` is whether `then` changes the brain, as [`pick_brain`] takes it.
pub(crate) fn running<F, Fut>(
    args: &BrainArgs,
    fine_if_stopped: bool,
    writes: bool,
    then: F,
) -> Result<(), String>
where
    F: FnOnce(BrainName, Client) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let here = Here::new()?;
    let config = here.config()?;
    let brain = pick_brain(&here, &config, args.brain.as_deref(), writes)?;
    let opts = here.options(brain.clone());
    runtime()?.block_on(async {
        match Client::connect(opts).await {
            Ok(client) => then(brain, client).await,
            Err(e @ ClientError::NotRunning(_)) if fine_if_stopped => {
                println!("{e}");
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(upgrade: Option<&str>) -> moa_proto::StatusOk {
        serde_json::from_value(serde_json::json!({
            "brain": "default", "build": "b", "pid": 1, "launches": 1,
            "sessions": {}, "caller": "you", "upgrade": upgrade,
        }))
        .unwrap()
    }

    #[test]
    fn the_upgrade_line_shows_only_while_one_waits() {
        let lines = |u| status_lines(&"default", &status(u));
        assert_eq!(lines(None).last().unwrap(), "terminal: not connected");
        let waiting = "waiting for moa's turn";
        assert_eq!(
            lines(Some(waiting)).last().unwrap(),
            "upgrade: waiting for moa's turn"
        );
        let asked = "waiting for moa's turn: a question is waiting for you since Sun 15 Nov 12:00; \
                     answer it in moa's window";
        assert_eq!(
            lines(Some(asked)).last().unwrap(),
            &format!("upgrade: {asked}")
        );
        assert_eq!(lines(Some(asked)).len(), lines(None).len() + 1);
    }

    #[test]
    fn a_new_build_in_place_names_both() {
        assert_eq!(
            upgraded_line(&"default", "a", "b", "b", true),
            "moa upgraded (a → b)"
        );
    }

    #[test]
    fn a_new_build_by_restart_says_so() {
        assert_eq!(
            upgraded_line(&"default", "a", "b", "b", false),
            "moa default restarted instead of upgrading in place (a → b)"
        );
    }

    #[test]
    fn the_same_build_in_place_says_none_is_newer() {
        assert_eq!(
            upgraded_line(&"default", "a", "a", "a", true),
            "moa restarted on the same build (a); no newer build is installed"
        );
    }

    #[test]
    fn the_same_build_by_restart_names_the_brain() {
        assert_eq!(
            upgraded_line(&"default", "a", "a", "a", false),
            "moa default restarted on the same build (a); no newer build is installed"
        );
    }

    #[test]
    fn the_same_build_of_another_install_is_not_called_the_newest() {
        assert_eq!(
            upgraded_line(&"default", "a", "a", "m", true),
            "moa restarted on the same build (a); the daemon runs a different install than this moa (m)"
        );
        assert_eq!(
            upgraded_line(&"default", "a", "a", "m", false),
            "moa default restarted on the same build (a); the daemon runs a different install than this moa (m)"
        );
    }
}
