//! Which tabs run Codex: read from a tab's start command and from the argv and kept
//! environment of the processes in it, as Claude's are (`claude::agent`).

use moa_core::model::{AgentKind, PaneAgent};

use crate::argv::{last_component, launch};

/// The conversation an argv names: the word right after a `resume` that is the first word
/// after the program, unless it is a flag. `fork`, a bare `resume` (the picker), `resume
/// --last` and `exec resume X` name none.
fn conversation(args: &[String]) -> Option<String> {
    match args {
        [resume, id, ..] if resume == "resume" && !id.starts_with('-') && !id.is_empty() => {
            Some(id.clone())
        }
        _ => None,
    }
}

/// The agent an argv runs, if it is Codex: argv[0]'s last component is `codex` (a profile's
/// wrapper `exec`s the binary, argv unchanged). Its children (`codex-code-mode-host`, MCP
/// servers, the commands it runs) are not Codex. Leading `K=V` words and `env` are read as
/// Claude's are; `store_dir` is `CODEX_HOME`. `started_at` is left for the caller.
pub fn pane_agent(argv: &[String], env: &[(String, String)]) -> Option<PaneAgent> {
    let launch = launch(argv, env);
    let (program, args) = launch.words.split_first()?;
    if last_component(program) != "codex" {
        return None;
    }
    Some(PaneAgent {
        kind: AgentKind::Codex,
        store_dir: launch.var("CODEX_HOME"),
        conversation: conversation(args),
        moa_session: launch.var("MOA_SESSION"),
        moa_brain: launch.var("MOA_BRAIN"),
        title: launch.var("MOA_TITLE"),
        group: launch.var("MOA_GROUP"),
        started_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01b00000-0000-7000-8000-000000000001";

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_codex_argv_is_a_codex_agent() {
        let a = pane_agent(
            &words("/nix/store/x/bin/codex --no-daemon -C /tmp/lantern"),
            &env(&[
                ("CODEX_HOME", "/tmp/codex-c"),
                ("MOA_SESSION", "S"),
                ("MOA_BRAIN", "default"),
            ]),
        )
        .unwrap();
        assert_eq!(a.kind, AgentKind::Codex);
        assert_eq!(a.store_dir.as_deref(), Some("/tmp/codex-c"));
        assert_eq!(a.moa_session.as_deref(), Some("S"));
        assert_eq!(a.moa_brain.as_deref(), Some("default"));
        assert_eq!(a.conversation, None);
        assert_eq!(a.started_at, None);
    }

    #[test]
    fn resume_names_the_conversation() {
        let a = pane_agent(&words(&format!("codex resume {ID} --no-daemon")), &[]).unwrap();
        assert_eq!(a.conversation.as_deref(), Some(ID));
    }

    #[test]
    fn what_isnt_the_agent_or_names_no_conversation() {
        for line in [
            "codex-code-mode-host --listen /tmp/x",
            "codex.sh",
            "node /x/codex",
            "bash codex",
        ] {
            assert_eq!(pane_agent(&words(line), &[]), None, "{line}");
        }
        for line in [
            format!("codex fork {ID}"),
            "codex resume".to_string(),
            "codex resume --last".to_string(),
            format!("codex exec resume {ID}"),
            format!("codex --no-daemon resume {ID}"),
            "codex --no-daemon resume".to_string(),
        ] {
            let a = pane_agent(&words(&line), &[]).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(a.kind, AgentKind::Codex, "{line}");
            assert_eq!(a.conversation, None, "{line}");
        }
    }

    #[test]
    fn leading_assignments_and_env_are_read() {
        let a = pane_agent(
            &words("env -u CODEX_HOME CODEX_HOME=/s codex"),
            &env(&[("CODEX_HOME", "/old")]),
        )
        .unwrap();
        assert_eq!(a.store_dir.as_deref(), Some("/s"));
        let a = pane_agent(&words("CODEX_HOME= codex"), &[]).unwrap();
        assert_eq!(a.store_dir, None);
        let a = pane_agent(
            &words("env -u CODEX_HOME codex"),
            &env(&[("CODEX_HOME", "/o")]),
        )
        .unwrap();
        assert_eq!(a.store_dir, None);
    }
}
