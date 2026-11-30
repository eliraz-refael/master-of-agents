//! `moa switch`: the move from the spike to v1, and back. The preflight, the dry run (L5):
//! what the switch would import, the moa.toml it would write from the spike's own config
//! (L4), and what would stop it; and the switch itself (L6): the preflight, the moa.toml
//! confirmed, then the nine steps (`steps`).

pub mod back;
mod dry;
mod log;
mod marks;
mod overrides;
pub mod progress;
pub mod spike;
pub mod spike_tmux;
pub mod steps;
pub mod toml;

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use jiff::tz::TimeZone;
use moa_core::config::{Config, ConfigError};
// The home folder as `~`: the home's path carries the login name.
use moa_core::folders::tilde;
use moa_platform::Paths;
use moa_platform::service::{self, ServiceError};
use moa_store::accounts::{AccountMap, ResolvedAccount};

use crate::adopt;
pub use overrides::Overrides;
use spike::{SpikeBrainAt, SpikeHome};
use toml::Proposal;

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SwitchArgs {
    #[command(subcommand)]
    pub back: Option<BackCmd>,
    /// Rehearse the switch: import each spike brain into a temporary folder, compare its
    /// export with the spike, and show the moa.toml. Nothing is changed.
    #[arg(long)]
    pub dry_run: bool,
    /// Switch without asking (needed when there is no terminal to ask in)
    #[arg(long)]
    pub yes: bool,
    /// Show account names and folders (for your own terminal only)
    #[arg(long)]
    pub names: bool,
    /// Print the dry run as JSON
    #[arg(long)]
    pub json: bool,
    /// The spike's folder (holding moa-proto/ and master-chat/); the default is found from
    /// the moa on your PATH
    #[arg(long, value_name = "DIR")]
    pub spike: Option<PathBuf>,
    /// The moa the spike's hooks hand over to once switched, with a moactl link beside it;
    /// the default is your profile's
    #[arg(long, value_name = "PATH")]
    pub exe: Option<PathBuf>,
    /// The account a store belongs to, NAME=STORE (repeatable)
    #[arg(long, value_name = "NAME=STORE")]
    pub account: Vec<String>,
    /// A brain's folders, in place of the proposed ones, B=DIR[:DIR] (repeatable)
    #[arg(long, value_name = "B=DIR[:DIR]")]
    pub folders: Vec<String>,
    /// The account a brain's moa runs on, B=NAME (repeatable)
    #[arg(long, value_name = "B=NAME")]
    pub moa_account: Vec<String>,
    /// Your time zone (IANA name or POSIX string); the default is this machine's
    #[arg(long)]
    pub tz: Option<String>,
}

#[derive(Subcommand)]
pub enum BackCmd {
    /// Go back to the spike: stop v1, write its brains back for the spike, remove the flag.
    Back,
}

/// What the switch says when the flag is there already.
const ALREADY: &str = "moa is already switched over; moa switch back first";

/// What the preflight found, with nothing wrong: what the switch's steps work from.
pub struct Plan {
    pub home: SpikeHome,
    pub brains: Vec<SpikeBrainAt>,
    pub proposal: Proposal,
    pub exe: PathBuf,
    /// The zone the spike's times are read in, and the text given for it.
    pub tz: (TimeZone, Option<String>),
}

/// What the preflight found, whether or not something stops the switch: the dry run shows
/// all of it.
struct Survey {
    home: SpikeHome,
    brains: Vec<SpikeBrainAt>,
    proposal: Result<Proposal, Vec<String>>,
    /// The accounts in `account #n` order, refused or not.
    numbering: Vec<ResolvedAccount>,
    exe: Result<PathBuf, String>,
    tz: (TimeZone, Option<String>),
    /// What else stops the switch: the flag already there, a v1 moa running.
    blocked: Vec<String>,
}

/// L6's preflight, minus the confirmation: the spike is found; no flag; no v1 moa holds a
/// brain's lock; the exe is stable, with `moactl` beside it; every account is resolved and
/// the moa.toml loads. Anything wrong is one line each, and nothing is changed.
pub fn preflight(args: &SwitchArgs, paths: &Paths) -> Result<Plan, Vec<String>> {
    // Switched over already (or stopped part-way): that is the one thing to say (Review
    // Focus 3). The daemons it runs are its own, not another reason.
    if paths.live_flag().symlink_metadata().is_ok() {
        return Err(vec![ALREADY.into()]);
    }
    let s = survey(args, paths).map_err(|e| vec![e])?;
    let refusals = s.refusals();
    match (s.proposal, s.exe) {
        (Ok(proposal), Ok(exe)) if refusals.is_empty() => Ok(Plan {
            home: s.home,
            brains: s.brains,
            proposal,
            exe,
            tz: s.tz,
        }),
        _ => Err(refusals),
    }
}

/// Everything the preflight looks at, read and never changed. `Err` only when it can't look:
/// no spike, a bad flag, an unknown zone.
fn survey(args: &SwitchArgs, paths: &Paths) -> Result<Survey, String> {
    let home = paths.home();
    let tz = adopt::zone(args.tz.as_deref())?;
    let overrides = Overrides::from_flags(&args.account, &args.folders, &args.moa_account, home)?;
    let path_env = std::env::var_os("PATH");
    let spike = SpikeHome::find(args.spike.as_deref(), home, path_env.as_deref())?;
    let brains = spike.brains();
    // The real switch runs in your own terminal and shows names (call 10).
    let names = args.names || !args.dry_run;
    let built = Proposal::build(&spike, &brains, &overrides, path_env.as_deref(), names);

    let mut blocked = Vec::new();
    if paths.live_flag().symlink_metadata().is_ok() {
        blocked.push(ALREADY.to_string());
    }
    blocked.extend(progress::refusal(paths));
    for b in &brains {
        if let Err(e) = adopt::refuse_running(paths, &b.name) {
            blocked.push(e);
        }
    }
    Ok(Survey {
        exe: stable_exe(args.exe.as_deref(), home, names),
        home: spike,
        brains,
        proposal: built.proposal,
        numbering: built.numbering,
        tz,
        blocked,
    })
}

impl Survey {
    /// Every line that stops the switch, most pressing first.
    fn refusals(&self) -> Vec<String> {
        let mut out = self.blocked.clone();
        out.extend(self.exe.as_ref().err().cloned());
        if let Err(lines) = &self.proposal {
            out.extend(lines.iter().cloned());
        }
        out
    }

    /// The accounts as the import and the export see them, numbered in advance as the
    /// proposal numbers them, so a report never calls one account by two numbers: the
    /// proposal's moa.toml (L5), else, when it's refused, the accounts as they were found.
    fn account_map(&self) -> Result<AccountMap, String> {
        let home = &self.home.home;
        let (map, order) = match &self.proposal {
            Ok(p) => {
                let config = Config::parse(&p.to_toml(), home)
                    .map_err(|_: ConfigError| "the moa.toml it would write doesn't load")?;
                (AccountMap::from_config(&config, home), p.numbered())
            }
            Err(_) => {
                let map =
                    self.numbering
                        .iter()
                        .fold(AccountMap::new(home.clone()), |m, a| match &a.store {
                            Some(store) => m.with_kind(a.name.clone(), store.clone(), a.kind),
                            None => m,
                        });
                (
                    map,
                    self.numbering.iter().map(|a| a.name.as_str()).collect(),
                )
            }
        };
        Ok(map.with_numbering(order))
    }
}

/// The moa the flag will name (L2): `service::stable_exe`'s, with a `moactl` beside it that
/// is the same file. Its path is shown only with `names`: it can carry the login name.
fn stable_exe(given: Option<&Path>, home: &Path, names: bool) -> Result<PathBuf, String> {
    let exe = match service::stable_exe(given, home) {
        Ok(exe) => exe,
        Err(ServiceError::NotAbsolute(_)) if !names => {
            return Err("--exe must be a full path".into());
        }
        Err(e) => return Err(e.to_string()),
    };
    let (at, beside) = match (names, given.is_some()) {
        (true, _) => {
            let shown = tilde(&exe.to_string_lossy(), home);
            (format!("at {shown}"), shown)
        }
        (false, true) => (
            "where --exe points".to_string(),
            "the moa --exe names".to_string(),
        ),
        (false, false) => (
            "where the switch looks (--names shows it)".to_string(),
            "the moa the switch would use (--names shows it)".to_string(),
        ),
    };
    if !exe.is_file() {
        return Err(format!("there's no moa {at}"));
    }
    let moactl = exe.with_file_name("moactl");
    match (std::fs::canonicalize(&exe), std::fs::canonicalize(&moactl)) {
        (Ok(a), Ok(b)) if a == b => {}
        _ => return Err(format!("put a moactl link beside {beside} first")),
    }
    // Step 6 starts its daemons from this moa and talks to them as this one: they must be
    // the same build, or this switch would meet another install's daemons.
    match moa_platform::build_id_of(&exe) {
        Ok(b) if b == moa_platform::build_id() => Ok(exe),
        Err(e) => Err(format!("can't read the moa {at}: {e}")),
        Ok(_) => Err(format!(
            "the moa {at} is another build than this one; run the switch with that moa, or \
             pass --exe with this one's path"
        )),
    }
}

pub fn switch(args: &SwitchArgs) -> Result<(), String> {
    let paths = Paths::from_env().map_err(|e| e.to_string())?;
    if args.back.is_some() {
        return back::run(args, &paths);
    }
    if args.dry_run {
        return dry::dry_run(args, &paths);
    }
    let refuse = |lines: &[String]| {
        let mut err = std::io::stderr();
        for line in lines {
            let _ = writeln!(err, "the switch can't start: {line}");
        }
        "nothing was changed".to_string()
    };
    let plan = preflight(args, &paths).map_err(|lines| refuse(&lines))?;
    let tmux = moa_platform::which("tmux", std::env::var_os("PATH").as_deref())
        .ok_or_else(|| refuse(&["there's no tmux on your PATH".to_string()]))?;
    if let Some(line) = progress::note(&paths) {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    confirm(args, &plan)?;
    let mut ctx = steps::SwitchCtx {
        log: log::SwitchLog::open(&paths),
        stamp: jiff::Timestamp::now()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string(),
        paths,
        plan,
        tmux,
        snapshots: Vec::new(),
        record: steps::Record::default(),
    };
    steps::run_all(&mut ctx)?;
    ctx.log
        .line("switched: run moa (and moa <brain>) in a new terminal tab");
    Ok(())
}

/// Call 10: the moa.toml the switch will write, with names (it only runs in your own
/// terminal), and `[y/N]` on a terminal; without one, `--yes` is the answer.
fn confirm(args: &SwitchArgs, plan: &Plan) -> Result<(), String> {
    // A closed pipe is no reason to fail.
    let _ = write!(std::io::stdout(), "{}", plan.proposal.render(true));
    if args.yes {
        return Ok(());
    }
    let declined = "nothing was changed".to_string();
    if !std::io::stdin().is_terminal() {
        let _ = writeln!(
            std::io::stderr(),
            "the switch asks before it changes anything: run it in your terminal, or pass --yes"
        );
        return Err(declined);
    }
    let _ = write!(
        std::io::stderr(),
        "switch to moa with this moa.toml? [y/N] "
    );
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(declined),
    }
}
