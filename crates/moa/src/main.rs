use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use moa_proto::cli::{Moactl, VERB_NAMES};

mod adopt;
mod console;
mod ctl;
mod daemon;
mod front;
mod hook;
mod panel;
mod service;
mod sql;
mod switch;

#[derive(Parser)]
#[command(name = "moa", version, args_conflicts_with_subcommands = true)]
struct Cli {
    /// The brain to open; the default is `default`.
    brain: Option<String>,
    /// Open a moa of its own under ~/.local/state/moa-sandbox, apart from your real one.
    #[arg(long)]
    sandbox: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Import a spike brain into a v1 brain. Without --into it is a dry run.
    AdoptSpike(adopt::AdoptArgs),
    /// Write a v1 brain back out in the spike's format.
    ExportSpike(adopt::ExportArgs),
    /// Run the daemon for a brain (started by the other commands, or by launchd/systemd).
    Daemon(daemon::DaemonArgs),
    /// Say whether the brain's moa is running, and who you are to it.
    Status(ctl::StatusArgs),
    /// Show a live view of the brain in this terminal: its sessions, plan, status and more.
    Panel(panel::PanelArgs),
    /// Find a session and jump to it: the picker, as a popup.
    Pick(panel::PickArgs),
    /// Stop the brain's moa.
    Shutdown(ctl::BrainArgs),
    /// Upgrade the brain's moa to the build installed now, once moa is between turns.
    Upgrade(ctl::BrainArgs),
    /// Print this program's build.
    #[command(hide = true)]
    BuildId,
    /// A read-only SQL shell on a brain: one statement, or one per line on stdin.
    Sql(sql::SqlArgs),
    /// Talk to moa's own agent: `console prompt`, `console cancel` or `console feed`.
    Console(console::ConsoleArgs),
    /// Start a brain's moa at login: `service install` or `service uninstall`.
    Service(service::ServiceArgs),
    /// Move from the spike to moa: `switch --dry-run` rehearses it, changing nothing.
    Switch(switch::SwitchArgs),
}

/// Whether this is a `moactl` call: run as `moactl`, or `moa` followed by a verb (the first
/// word that isn't a flag, so `moa --json ls` works too).
fn is_moactl(args: &[OsString]) -> bool {
    let named_moactl = args
        .first()
        .and_then(|a| Path::new(a).file_name())
        .is_some_and(|n| n == "moactl");
    named_moactl
        || args
            .iter()
            .skip(1)
            .find(|a| !a.to_string_lossy().starts_with('-'))
            .is_some_and(|a| VERB_NAMES.contains(&&*a.to_string_lossy()))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    // The agent's hook: no clap, no runtime, nothing that can fail the agent.
    if args.get(1).is_some_and(|a| a == "hook") {
        return hook::run(&args);
    }
    // This moa's build and the path it was run as, named now: a program replaced while it
    // runs (a rebuild, an upgrade) must not make it claim the new build when it first says
    // hello, or name the old file as its own. The hook above never says hello, and its 15 ms
    // aren't spent on this.
    moa_platform::build_id();
    moa_platform::invoked_exe();
    if is_moactl(&args) {
        // `moa ls` is `moactl ls`: clap sees the name `moactl` either way.
        let rest = args.iter().skip(1).cloned();
        let argv = std::iter::once(OsString::from("moactl")).chain(rest);
        return ctl::run(Moactl::from_argv(argv).unwrap_or_else(|e| e.exit()));
    }
    let cli = Cli::parse();
    let result = match cli.command {
        Some(Command::AdoptSpike(args)) => adopt::adopt(&args),
        Some(Command::ExportSpike(args)) => adopt::export(&args),
        Some(Command::Daemon(args)) => return daemon::daemon(&args),
        Some(Command::Status(args)) => return ctl::status(&args),
        Some(Command::Shutdown(args)) => return ctl::shutdown(&args),
        Some(Command::Upgrade(args)) => return ctl::upgrade(&args),
        Some(Command::BuildId) => return ctl::print_build_id(),
        Some(Command::Panel(args)) => panel::panel(&args),
        Some(Command::Pick(args)) => panel::pick(&args),
        Some(Command::Sql(args)) => sql::sql(&args),
        Some(Command::Console(args)) => return console::console(&args),
        Some(Command::Service(args)) => service::service(&args),
        Some(Command::Switch(args)) => switch::switch(&args),
        None => {
            return front::front(&front::FrontArgs {
                brain: cli.brain,
                sandbox: cli.sandbox,
            });
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Not `eprintln!`, which panics when the terminal is gone (a panel whose tab
            // tmux killed).
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;
    use moa_core::config::RESERVED_BRAIN_NAMES;

    use super::*;

    /// T18: `moa <subcommand>` can't also open a brain of that name.
    #[test]
    fn every_verb_and_subcommand_is_reserved() {
        let mut cli = Cli::command();
        cli.build();
        let names: Vec<&str> = cli.get_subcommands().map(|c| c.get_name()).collect();
        assert!(names.contains(&"help"), "{names:?}");
        // `hook` is handled before clap sees the arguments, so clap doesn't list it; nor the
        // verbs, which `moa` hands to `moactl`.
        assert!(VERB_NAMES.contains(&"restart"));
        assert!(is_moactl(&["moa".into(), "restart".into(), "x".into()]));
        for name in names
            .into_iter()
            .chain(["hook"])
            .chain(VERB_NAMES.iter().copied())
        {
            assert!(
                RESERVED_BRAIN_NAMES.contains(&name),
                "{name} isn't reserved"
            );
        }
    }

    #[test]
    fn console_parses() {
        let verb = |args: &[&str]| {
            let mut v = vec!["moa", "console"];
            v.extend(args);
            match Cli::try_parse_from(v).unwrap().command {
                Some(Command::Console(c)) => c,
                _ => panic!("not console"),
            }
        };
        let c = verb(&["prompt", "hello", "there"]);
        assert!(
            matches!(&c.verb, console::Verb::Prompt { text, .. } if text.join(" ") == "hello there")
        );
        let c = verb(&["prompt", "--", "-x"]);
        assert!(matches!(&c.verb, console::Verb::Prompt { text, .. } if text == &["-x"]));
        assert!(matches!(
            verb(&["cancel"]).verb,
            console::Verb::Cancel { .. }
        ));
        let c = verb(&["feed", "-n", "5"]);
        assert!(matches!(c.verb, console::Verb::Feed { lines: 5, .. }));
        assert!(matches!(
            verb(&["answer", "always"]).verb,
            console::Verb::Answer {
                answer: moa_core::op::PermAnswer::Always,
                ..
            }
        ));
        let v = ["moa", "console", "answer", "maybe"];
        assert!(Cli::try_parse_from(v).is_err());
        for sub in ["prompt hi", "cancel", "answer no", "feed"] {
            let mut a = vec!["--brain", "B"];
            a.splice(0..0, sub.split(' '));
            let c = verb(&a);
            let brain = match &c.verb {
                console::Verb::Prompt { brain, .. }
                | console::Verb::Cancel { brain }
                | console::Verb::Answer { brain, .. }
                | console::Verb::Feed { brain, .. } => brain,
            };
            assert_eq!(brain.brain.as_deref(), Some("B"));
        }
    }

    #[test]
    fn a_brain_or_a_subcommand_but_not_both() {
        let cli = Cli::try_parse_from(["moa", "work"]).unwrap();
        assert_eq!(cli.brain.as_deref(), Some("work"));
        assert!(cli.command.is_none() && !cli.sandbox);
        let cli = Cli::try_parse_from(["moa", "--sandbox"]).unwrap();
        assert!(cli.sandbox && cli.brain.is_none());
        // The order the front door's line inside another tmux gives.
        let cli = Cli::try_parse_from(["moa", "--sandbox", "work"]).unwrap();
        assert!(cli.sandbox && cli.command.is_none());
        assert_eq!(cli.brain.as_deref(), Some("work"));
        let cli = Cli::try_parse_from(["moa", "status"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Status(_))));
        assert!(cli.brain.is_none());
        assert!(Cli::try_parse_from(["moa", "work", "status"]).is_err());
        // After a flag only a brain can follow; the front door points to the command.
        let cli = Cli::try_parse_from(["moa", "--sandbox", "status"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.brain.as_deref(), Some("status"));
    }
}
