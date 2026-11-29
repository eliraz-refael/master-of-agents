//! `moa switch`: the move from the spike to v1, and back. For now, the preflight and the dry
//! run (L5): what the switch would import, the moa.toml it would write from the spike's own
//! config (L4), and what would stop it.

mod dry;
mod overrides;
pub mod spike;
pub mod toml;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use jiff::tz::TimeZone;
use moa_core::config::{Config, ConfigError};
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

/// What the preflight found, with nothing wrong: what the switch's steps work from.
pub struct Plan {
    #[expect(dead_code, reason = "the switch's steps read it")]
    pub home: SpikeHome,
    #[expect(dead_code, reason = "the switch's steps read it")]
    pub brains: Vec<SpikeBrainAt>,
    pub proposal: Proposal,
    #[expect(dead_code, reason = "the switch's steps read it")]
    pub exe: PathBuf,
    /// The zone the spike's times are read in, and the text given for it.
    #[expect(dead_code, reason = "the switch's steps read it")]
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
        blocked.push("moa is already switched over; moa switch back first".to_string());
    }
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
        (true, _) => (format!("at {}", tilde(&exe, home)), tilde(&exe, home)),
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
        (Ok(a), Ok(b)) if a == b => Ok(exe),
        _ => Err(format!("put a moactl link beside {beside} first")),
    }
}

/// `p` with the home folder as `~`: the home's path carries the login name.
fn tilde(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

pub fn switch(args: &SwitchArgs) -> Result<(), String> {
    let paths = Paths::from_env().map_err(|e| e.to_string())?;
    if args.back.is_some() {
        return Err("moa switch back isn't in this build yet".into());
    }
    if args.dry_run {
        return dry::dry_run(args, &paths);
    }
    match preflight(args, &paths) {
        Err(lines) => {
            let mut err = std::io::stderr();
            for line in &lines {
                let _ = writeln!(err, "the switch can't start: {line}");
            }
            Err("nothing was changed".into())
        }
        Ok(plan) => {
            // A closed pipe is no reason to fail.
            let _ = write!(std::io::stdout(), "{}", plan.proposal.render(true));
            Err("the switch's own steps aren't in this build yet; nothing was changed".into())
        }
    }
}
