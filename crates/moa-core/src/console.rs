//! The console's `/commands`: the list `/help` shows (and the palette and the buttons read),
//! and what a typed line runs. One grammar with `moactl`: a command that runs a verb is
//! parsed by the same parser as a suggestion's actions (`Deps.parse_command`), and none of
//! them is a turn of moa's but `/plan`, which asks moa's agent for today's plan as your own
//! prompt.

use std::path::Path;

use serde_json::json;

use crate::caffeinate::{self, Hand};
use crate::model::SuggestionAction;
use crate::op::{Done, NoParams, Op, PermAnswer};
use crate::ops::suggestions::split;
use crate::sleep::{self, SLEEP_AFTER_USAGE};
use crate::state::Deps;

/// One console command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Command {
    /// Its name, without the `/`.
    pub name: &'static str,
    /// One line on what it takes and does.
    pub help: &'static str,
    /// Runs, but `/help` and the palette leave it out.
    pub hidden: bool,
}

const fn shown(name: &'static str, help: &'static str) -> Command {
    Command {
        name,
        help,
        hidden: false,
    }
}

/// Every console command, in the order `/help` lists them.
pub const COMMANDS: &[Command] = &[
    shown("attention", "what needs you, ranked"),
    shown("brief", "the morning brief"),
    shown("plan", "moa drafts today's plan"),
    shown("ls", "list sessions (--all for the ended ones too)"),
    shown("open", "PATH: open a folder in a new agent session"),
    shown("resume", "SESSION: resume a session"),
    shown("focus", "SESSION: bring a session's tab to the screen"),
    shown("term", "[FOLDER]: a plain shell in a new tab"),
    shown(
        "layout",
        "list | show NAME | apply [NAME] | set NAME JSON: layouts",
    ),
    shown("close", "SESSION: close a session's agent"),
    shown("archive", "SESSION…: archive sessions"),
    shown(
        "bar",
        "[COMMAND…]: set the button bar; none puts moa's back",
    ),
    shown("new", "the next prompt starts a new thread"),
    shown("stop", "stop moa's turn"),
    shown("auto", "[on|off]: moa reads session reports on its own"),
    shown(
        "sleep",
        "[on|off|HOURS]: idle sessions go to sleep after HOURS",
    ),
    shown("account", "[NAME]: switch moa to another of your accounts"),
    shown(
        "caffeinate",
        "[on|off|no]: keep the machine awake while agents work",
    ),
    shown("suggestions", "moa's open suggestions"),
    shown("setup", "track your accounts' sessions (later)"),
    shown("copy", "[N]: copy moa's last reply (or the Nth from last)"),
    shown("help", "these commands"),
    shown("quit", "close the console"),
    Command {
        name: "permission",
        help: "ID once|always|no: answer moa's agent",
        hidden: true,
    },
    Command {
        name: "suggestion",
        help: "yes|no|later ID, or answer ID CHOICE: answer a suggestion",
        hidden: true,
    },
];

/// The `moactl` verbs a console command may run.
pub const VERBS: &[&str] = &[
    "ls",
    "brief",
    "attention",
    "open",
    "resume",
    "focus",
    "term",
    "layout",
    "close",
    "archive",
    "suggestion",
];

/// Commands that come in a later version of moa.
const LATER: &[&str] = &["setup"];

/// What a `/permission` line that isn't one is told.
pub const PERMISSION_USAGE: &str = "/permission takes a request's id, then once, always or no";

/// What an `/auto` line that isn't one is told.
pub const AUTO_USAGE: &str = "/auto takes on or off";

/// What an `/account` line that isn't one is told.
pub const ACCOUNT_USAGE: &str = "/account takes one account's name";

/// The request and the answer the words after `/permission` give: a request's id, then
/// `once`, `always` or `no`, and nothing more.
pub fn permission_args<S: AsRef<str>>(args: &[S]) -> Option<(i64, PermAnswer)> {
    let [id, answer] = args else {
        return None;
    };
    Some((id.as_ref().parse().ok()?, answer.as_ref().parse().ok()?))
}

/// What a command that isn't one is told.
pub fn unknown(name: &str) -> String {
    format!("there's no /{name} command; /help lists them")
}

/// What a console line comes to: an op to run as if it had been sent, or the command list.
/// Short-lived: it is matched as soon as it is made.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Debug)]
pub enum Parsed {
    Run(Op),
    Help,
}

/// Parses a `/command` line without running it. A relative path is relative to `cwd`, else
/// home.
pub fn parse(line: &str, cwd: Option<&Path>, deps: &Deps) -> Result<Parsed, String> {
    parse_with(line, cwd, deps, false)
}

/// Checks `line` as a button's command without running it. A button is pressed later, from
/// wherever the console is, so its folder must be a full path, and whether the folder is
/// there is checked when it's pressed.
pub fn parse_button(line: &str, deps: &Deps) -> Result<Parsed, String> {
    parse_with(line, None, deps, true)
}

fn parse_with(line: &str, cwd: Option<&Path>, deps: &Deps, button: bool) -> Result<Parsed, String> {
    let Some(rest) = line.trim().strip_prefix('/') else {
        return Err("a command starts with /".into());
    };
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        return Err("a command's name goes right after the /; /help lists them".into());
    }
    let SuggestionAction { verb: name, args } = split(rest)?;
    if !COMMANDS.iter().any(|c| c.name == name) {
        return Err(unknown(&name));
    }
    match name.as_str() {
        "help" | "new" | "stop" | "plan" if !args.is_empty() => {
            Err(format!("/{name} takes nothing after it"))
        }
        "help" => Ok(Parsed::Help),
        "new" => Ok(Parsed::Run(Op::ConsoleNew(NoParams))),
        // moa's agent is prompted as you, and drafts the day.
        "plan" => Ok(Parsed::Run(Op::PlanAsk(NoParams))),
        // `console.cancel`, as Esc in the cockpit's console: the popup's Esc closes it.
        "stop" => Ok(Parsed::Run(Op::ConsoleCancel(NoParams))),
        // The op checks each entry, as it does for `moactl bar`.
        "bar" => Ok(Parsed::Run(Op::BarSet {
            commands: args,
            user: true,
        })),
        // The strip's buttons send `on` and `no`. A word that isn't one is told so here, so
        // a button that can't run isn't set.
        "caffeinate" => {
            let to = match args.as_slice() {
                [] => None,
                [word] => Some(word.clone()),
                _ => return Err(caffeinate::USAGE.into()),
            };
            Hand::from_word(to.as_deref())?;
            Ok(Parsed::Run(Op::Caffeinate { to }))
        }
        // A permission card's buttons send it.
        "permission" => match permission_args(&args) {
            Some((id, answer)) => Ok(Parsed::Run(Op::ConsolePermission {
                id: Some(id),
                answer,
            })),
            None => Err(PERMISSION_USAGE.into()),
        },
        "auto" => {
            let on = match args.as_slice() {
                [] => None,
                [w] if w == "on" => Some(true),
                [w] if w == "off" => Some(false),
                _ => return Err(AUTO_USAGE.into()),
            };
            Ok(Parsed::Run(Op::ConsoleAuto { on }))
        }
        "sleep" => {
            let value = match args.as_slice() {
                [] => None,
                // Checked here as the op checks it, so a button that can't run isn't set.
                [word] => sleep::stored(word).map(|_| Some(word.clone()))?,
                _ => return Err(SLEEP_AFTER_USAGE.into()),
            };
            Ok(Parsed::Run(Op::ConsoleSleepAfter { value }))
        }
        "account" => {
            let name = match args.as_slice() {
                [] => None,
                [name] => Some(name.clone()),
                _ => return Err(ACCOUNT_USAGE.into()),
            };
            Ok(Parsed::Run(Op::ConsoleAccount { name }))
        }
        // The console closes its own panel; a `/quit` sent here has nothing to close.
        "quit" => Err("/quit is the console's own: it closes the console's panel".into()),
        // The console copies on its own machine; the daemon has nothing to copy to.
        "copy" => Err("/copy runs in the console".into()),
        n if LATER.contains(&n) => Err(format!("/{n} comes in a later version of moa")),
        _ => {
            let Some(grammar) = deps.parse_command else {
                return Err("console commands need the moactl grammar".into());
            };
            let verb = match name.as_str() {
                "suggestions" => SuggestionAction {
                    verb: "suggestion".into(),
                    args: std::iter::once("ls".to_string()).chain(args).collect(),
                },
                _ => SuggestionAction { verb: name, args },
            };
            if button {
                return grammar(&verb, None, &deps.home).map(Parsed::Run);
            }
            let home = Some(deps.home.as_path()).filter(|h| !h.as_os_str().is_empty());
            let op = grammar(&verb, cwd.or(home), &deps.home)?;
            folder_checked(op, deps).map(Parsed::Run)
        }
    }
}

/// The folder `/open` or `/term` names is there, spelled as the system spells it, as
/// `moactl` has it before it sends either. The daemon never makes a folder (`moactl open`
/// does).
fn folder_checked(mut op: Op, deps: &Deps) -> Result<Op, String> {
    if let Op::SessionOpen { path, .. } | Op::TermOpen { path, .. } = &mut op {
        if !(deps.is_dir)(path) {
            return Err(format!("no folder {}", path.display()));
        }
        *path = (deps.canonical)(path);
    }
    Ok(op)
}

/// `/help`'s reply: every command that isn't hidden, one Markdown bullet each.
pub fn help() -> Done {
    let listed = COMMANDS.iter().filter(|c| !c.hidden);
    let text = listed
        .clone()
        .map(|c| format!("- `/{}` {}", c.name, c.help))
        .collect::<Vec<_>>()
        .join("\n");
    let names: Vec<&str> = listed.map(|c| c.name).collect();
    Done {
        text,
        data: json!({ "commands": names }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verb_has_its_command() {
        for v in VERBS {
            assert!(COMMANDS.iter().any(|c| c.name == *v), "{v}");
        }
    }

    #[test]
    fn only_suggestion_is_hidden() {
        let hidden: Vec<_> = COMMANDS
            .iter()
            .filter(|c| c.hidden)
            .map(|c| c.name)
            .collect();
        assert_eq!(hidden, ["permission", "suggestion"]);
    }

    #[test]
    fn lines_that_arent_commands_are_refused_before_the_grammar() {
        let deps = Deps::default();
        let no = |line: &str| parse(line, None, &deps).unwrap_err();
        assert_eq!(no("ls"), "a command starts with /");
        assert_eq!(no("  "), "a command starts with /");
        assert_eq!(no("/nope"), "there's no /nope command; /help lists them");
        assert_eq!(no("/setup"), "/setup comes in a later version of moa");
        assert_eq!(no("/new now"), "/new takes nothing after it");
        assert_eq!(
            no("/ ls"),
            "a command's name goes right after the /; /help lists them"
        );
        assert_eq!(no("/focus \"Rust"), "missing closing quote");
        // Without the grammar, a verb can't be parsed.
        assert_eq!(no("/ls"), "console commands need the moactl grammar");
        assert_eq!(parse(" /help ", None, &deps), Ok(Parsed::Help));
        assert_eq!(
            parse("/bar /ls \"/focus x\"", None, &deps),
            Ok(Parsed::Run(Op::BarSet {
                commands: vec!["/ls".into(), "/focus x".into()],
                user: true
            }))
        );
        assert_eq!(
            parse("/new", None, &deps),
            Ok(Parsed::Run(Op::ConsoleNew(NoParams)))
        );
    }

    #[test]
    fn permission_answers_a_request_by_id() {
        let deps = Deps::default();
        let answer = |id, answer| Ok(Parsed::Run(Op::ConsolePermission { id, answer }));
        assert_eq!(
            parse("/permission 12 once", None, &deps),
            answer(Some(12), PermAnswer::Once)
        );
        assert_eq!(
            parse("/permission 3 always", None, &deps),
            answer(Some(3), PermAnswer::Always)
        );
        assert_eq!(
            parse("/permission 3 no", None, &deps),
            answer(Some(3), PermAnswer::No)
        );
        let usage = Err(PERMISSION_USAGE.to_string());
        for line in [
            "/permission",
            "/permission 3",
            "/permission x no",
            "/permission 3 maybe",
            "/permission 3 no now",
        ] {
            assert_eq!(parse(line, None, &deps), usage, "{line}");
        }
    }

    /// `/copy` is the console panel's own: one that reaches the daemon is refused, whatever
    /// follows it; `/help` and the palette list it.
    #[test]
    fn copy_runs_in_the_console() {
        let deps = Deps::default();
        for line in ["/copy", "/copy 2"] {
            assert_eq!(
                parse(line, None, &deps),
                Err("/copy runs in the console".to_string()),
                "{line}"
            );
        }
        let copy = COMMANDS.iter().find(|c| c.name == "copy").expect("listed");
        assert!(!copy.hidden);
        assert_eq!(
            copy.help,
            "[N]: copy moa's last reply (or the Nth from last)"
        );
    }

    /// `/stop` stops moa's turn: it is `console.cancel`, needs no grammar, and takes nothing
    /// after it. `/help` and the palette list it.
    #[test]
    fn stop_is_console_cancel() {
        let deps = Deps::default();
        assert_eq!(
            parse("/stop", None, &deps),
            Ok(Parsed::Run(Op::ConsoleCancel(NoParams)))
        );
        assert_eq!(
            parse("/stop now", None, &deps),
            Err("/stop takes nothing after it".to_string())
        );
        let stop = COMMANDS.iter().find(|c| c.name == "stop").expect("listed");
        assert!(!stop.hidden);
        assert_eq!(stop.help, "stop moa's turn");
    }

    /// A grammar that answers with the verb, its words and the folder it was given.
    fn echo(a: &SuggestionAction, cwd: Option<&Path>, _home: &Path) -> Result<Op, String> {
        Ok(Op::SessionFind {
            q: format!("{} {:?} {:?}", a.verb, a.args, cwd),
        })
    }

    fn echoed(line: &str, cwd: Option<&Path>, home: &str) -> String {
        let deps = Deps {
            parse_command: Some(echo),
            home: home.into(),
            ..Deps::default()
        };
        match parse(line, cwd, &deps) {
            Ok(Parsed::Run(Op::SessionFind { q })) => q,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn a_path_is_relative_to_the_callers_folder_else_home() {
        let here = Path::new("/w/lantern");
        assert_eq!(
            echoed("/term", Some(here), "/h"),
            r#"term [] Some("/w/lantern")"#
        );
        assert_eq!(echoed("/term", None, "/h"), r#"term [] Some("/h")"#);
        assert_eq!(echoed("/term", None, ""), "term [] None");
        // A quoted title is one word; `/suggestions` is `suggestion ls`.
        assert_eq!(
            echoed("/focus \"Rust scaffold\"", None, "/h"),
            r#"focus ["Rust scaffold"] Some("/h")"#
        );
        assert_eq!(
            echoed("/suggestions", None, "/h"),
            r#"suggestion ["ls"] Some("/h")"#
        );
    }
}
