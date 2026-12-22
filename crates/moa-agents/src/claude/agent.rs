//! Which tabs run Claude (R9): read from a tab's start command, as tmux kept it, and from
//! the argv and kept environment of the processes in it.

use std::path::Path;

use moa_core::model::{AgentKind, PaneAgent};

use crate::argv::{last_component, launch};

/// The conversation an argv names: `--resume X`, `--resume=X`, `-r X`, `--session-id X` or
/// `--session-id=X`. A flag followed by another flag, or by nothing, names none.
fn conversation(args: &[String]) -> Option<String> {
    let mut words = args.iter().peekable();
    while let Some(word) = words.next() {
        let value = match word.as_str() {
            // A following flag is left to be read in its turn (`-r --session-id X`).
            "--resume" | "-r" | "--session-id" => {
                words.next_if(|w| !w.starts_with('-')).map(String::as_str)
            }
            w => w
                .strip_prefix("--resume=")
                .or_else(|| w.strip_prefix("--session-id=")),
        };
        if let Some(v) = value.filter(|v| !v.is_empty() && !v.starts_with('-')) {
            return Some(v.to_string());
        }
    }
    None
}

/// The agent an argv runs, if it is Claude (R9):
/// - argv[0]'s last component is `claude`;
/// - or argv[0] is `node` or `bun`, and argv[1]'s last component is `claude` or it ends in
///   `claude-code/cli.js`.
///
/// Leading `K=V` words are read as environment, after `env` (its `-u NAME` and `-i` options
/// too). `env` fills `moa_session`, `moa_brain`, `store_dir` (`CLAUDE_CONFIG_DIR`), `title`
/// and `group`; an empty value counts as none. `started_at` is left for the caller.
pub fn pane_agent(argv: &[String], env: &[(String, String)]) -> Option<PaneAgent> {
    let launch = launch(argv, env);
    let (program, args) = launch.words.split_first()?;
    let args = match (last_component(program), args.split_first()) {
        ("claude", _) => args,
        ("node" | "bun", Some((script, rest)))
            if last_component(script) == "claude" || script.ends_with("claude-code/cli.js") =>
        {
            rest
        }
        _ => return None,
    };
    Some(PaneAgent {
        kind: AgentKind::Claude,
        store_dir: launch.var("CLAUDE_CONFIG_DIR"),
        conversation: conversation(args),
        moa_session: launch.var("MOA_SESSION"),
        moa_brain: launch.var("MOA_BRAIN"),
        title: launch.var("MOA_TITLE"),
        group: launch.var("MOA_GROUP"),
        started_at: None,
    })
}

/// Claude's project folder name for a cwd: every character that isn't ASCII alphanumeric
/// becomes `-`. `/Users/x/a.b` is `-Users-x-a-b`.
pub fn project_slot(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}
