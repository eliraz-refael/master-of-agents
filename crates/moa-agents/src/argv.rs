//! What both kinds of agent recognisers read the same way: an argv's leading `K=V` and `env`
//! words, and the view-merge of one tab's start command and process.

use moa_core::model::PaneAgent;

/// The last path component of a word: `/opt/bin/claude` is `claude`.
pub(crate) fn last_component(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// A shell-style `NAME=value` word, split.
fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    let ok = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then_some((name, value))
}

/// The environment an argv runs under and the words left once its leading `K=V` words and
/// `env` (with `-i` and `-u NAME`) are read over `env`.
pub(crate) struct Launch<'a> {
    env: Vec<(&'a str, &'a str)>,
    /// The program and its arguments.
    pub words: &'a [String],
}

impl Launch<'_> {
    /// An environment value; an empty one counts as none.
    pub fn var(&self, key: &str) -> Option<String> {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
            .filter(|v| !v.is_empty())
    }
}

/// Reads the leading `K=V` and `env` words of `argv` over `env`.
pub(crate) fn launch<'a>(argv: &'a [String], env: &'a [(String, String)]) -> Launch<'a> {
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut words = argv;
    while let Some((first, rest)) = words.split_first() {
        if let Some((k, v)) = assignment(first) {
            env.retain(|(name, _)| *name != k);
            env.push((k, v));
            words = rest;
        } else if last_component(first) == "env" {
            words = rest;
            loop {
                match words {
                    [i, more @ ..] if i == "-i" => {
                        env.clear();
                        words = more;
                    }
                    [u, name, more @ ..] if u == "-u" => {
                        env.retain(|(k, _)| *k != name.as_str());
                        words = more;
                    }
                    _ => break,
                }
            }
        } else {
            break;
        }
    }
    Launch { env, words }
}

/// One view of a tab from its start command and its running process (R9's order). The
/// session is `MOA_SESSION` from the process's environment; the conversation is the start
/// command's, then the process argv's (Node can retitle a running Claude to plain
/// `claude`). Store, brain, title and group come from the process's environment first, then
/// from `K=V` words in the start command. The start time is the process's. When the two
/// views are of different kinds, the process's wins whole.
pub fn merge(start: Option<PaneAgent>, process: Option<PaneAgent>) -> Option<PaneAgent> {
    let (start, process) = match (start, process) {
        (None, None) => return None,
        (Some(one), None) | (None, Some(one)) => return Some(one),
        (Some(start), Some(process)) => (start, process),
    };
    if start.kind != process.kind {
        return Some(process);
    }
    Some(PaneAgent {
        kind: process.kind,
        store_dir: process.store_dir.or(start.store_dir),
        conversation: start.conversation.or(process.conversation),
        moa_session: process.moa_session.or(start.moa_session),
        moa_brain: process.moa_brain.or(start.moa_brain),
        title: process.title.or(start.title),
        group: process.group.or(start.group),
        started_at: process.started_at,
    })
}

#[cfg(test)]
mod tests {
    use moa_core::UtcMs;
    use moa_core::model::AgentKind;

    use super::*;

    /// A view of kind `kind` with every field set from `tag`.
    fn view(kind: AgentKind, tag: &str, at: i64) -> PaneAgent {
        PaneAgent {
            kind,
            store_dir: Some(format!("{tag}-store")),
            conversation: Some(format!("{tag}-conv")),
            moa_session: Some(format!("{tag}-session")),
            moa_brain: Some(format!("{tag}-brain")),
            title: Some(format!("{tag}-title")),
            group: Some(format!("{tag}-group")),
            started_at: Some(UtcMs(at)),
        }
    }

    /// A view of kind `kind` that knows nothing.
    fn bare(kind: AgentKind) -> PaneAgent {
        PaneAgent {
            kind,
            store_dir: None,
            conversation: None,
            moa_session: None,
            moa_brain: None,
            title: None,
            group: None,
            started_at: None,
        }
    }

    #[test]
    fn views_of_different_kinds_return_the_process_whole() {
        let start = view(AgentKind::Claude, "start", 1);
        let process = bare(AgentKind::Codex);
        assert_eq!(merge(Some(start), Some(process.clone())), Some(process));
    }

    #[test]
    fn two_codex_views_merge_field_by_field() {
        let start = view(AgentKind::Codex, "start", 1);
        let process = PaneAgent {
            store_dir: Some("process-store".into()),
            moa_session: Some("process-session".into()),
            started_at: Some(UtcMs(2)),
            ..bare(AgentKind::Codex)
        };
        let merged = merge(Some(start), Some(process)).unwrap();
        assert_eq!(merged.kind, AgentKind::Codex);
        assert_eq!(merged.store_dir.as_deref(), Some("process-store"));
        assert_eq!(merged.conversation.as_deref(), Some("start-conv"));
        assert_eq!(merged.moa_session.as_deref(), Some("process-session"));
        assert_eq!(merged.moa_brain.as_deref(), Some("start-brain"));
        assert_eq!(merged.title.as_deref(), Some("start-title"));
        assert_eq!(merged.group.as_deref(), Some("start-group"));
        assert_eq!(merged.started_at, Some(UtcMs(2)));
    }
}
