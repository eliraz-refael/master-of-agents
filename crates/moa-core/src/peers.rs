//! What a new session is told about its peers (A12): every session moa launched is told at
//! its start that it can ask the other agents and moa, and how. The injected plugin's
//! `moa-peers` skill says the same, and more.

use crate::asks::ASK_WAIT_DEFAULT_MS;
use crate::model::AgentKind;
use crate::time::MINUTE;

/// The note a session moa launched is given as its `SessionStart` context (A13). Its "9
/// minutes" is `ask`'s default wait, and the Bash timeout is the longest Claude Code's Bash
/// tool takes, which outlasts it.
pub const PEERS_NOTE: &str = "\
moa: you can message the other agents in this cockpit, and moa itself.
- `moactl peers` lists them. `moactl ask NAME \"TEXT\"` asks one and waits for the reply,
  up to 9 minutes: run it with a Bash timeout of 600000 ms.
- \"no reply yet\" means it's still open: `moactl reply ID` waits again. `moactl asks`
  lists recent asks.
- A message starting `[moa · message from NAME · ask #N]` is an ask to you: your reply
  that turn goes back to NAME as the answer.";

/// The note a Codex agent moa launched is given at its start. There is no skill behind it, so
/// it says all of it. Its "9 minutes" is `ask`'s default wait and its 8000 is the longest ask;
/// a test holds both. It says nothing of a Bash timeout: Codex's shell tool has none to set.
pub const CODEX_PEERS_NOTE: &str = "\
moa: you can message the other agents in this cockpit, and moa itself, with `moactl`.
moa's rules let `moactl peers`, `ask`, `asks` and `reply` run outside the sandbox without
asking. If one is still blocked (\"Operation not permitted\"), run it again with escalated
permissions.
- `moactl peers` lists them: handle, label, state, folder. `moactl ask NAME \"TEXT\"` asks
  one and waits for the reply, up to 9 minutes. NAME is a handle, a session's title, or
  `moa`.
- Ask only for what only that agent knows: what it's doing, what it decided, what it
  found. What you can read yourself (files, git, the web), read yourself. An ask takes the
  other agent's whole turn.
- Keep the question short and self-contained, with full paths: the other agent hasn't seen
  your conversation. An ask is at most 8000 characters.
- \"no reply yet\" means it's still open: `moactl reply ID` waits again. An error means no
  answer will come: carry on without it, or tell the user. `moactl asks` lists recent
  asks.
- A message starting `[moa · message from NAME · ask #N]` is an ask to you: answer it in
  one reply, that turn. Your final message of the turn goes back to NAME as the answer.
  Don't ask NAME anything back while you answer.";

/// The longest timeout Claude Code's Bash tool takes, in ms: the note's.
const BASH_TIMEOUT_MAX_MS: i64 = 600_000;

// The note's numbers: the default wait is 9 minutes, and a Bash call that long survives it.
const _: () = assert!(ASK_WAIT_DEFAULT_MS == 9 * MINUTE);
const _: () = assert!(ASK_WAIT_DEFAULT_MS < BASH_TIMEOUT_MAX_MS);

/// The note a `SessionStart` is answered with: the `kind`'s note when moa `launched` its
/// agent, so the agent has moa's plugin and its skill (Claude) or its rules (Codex). The
/// caller tells that by the start's `MOA_SESSION` naming the session: moa's launch sets it in
/// the tab's environment before the agent runs. The tab's binding can't tell it: tmux's
/// answer commits that, and a fast agent's start can come first. An adopted agent moa didn't
/// start carries no `MOA_SESSION`, and gets nothing.
pub(crate) fn peers_note(kind: AgentKind, launched: bool) -> Option<String> {
    let note = match kind {
        AgentKind::Claude => PEERS_NOTE,
        AgentKind::Codex => CODEX_PEERS_NOTE,
    };
    launched.then(|| note.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asks::ASK_TEXT_MAX;

    #[test]
    fn the_codex_note_names_moas_limits() {
        assert!(CODEX_PEERS_NOTE.contains(&format!("{} minutes", ASK_WAIT_DEFAULT_MS / MINUTE)));
        assert!(CODEX_PEERS_NOTE.contains(&ASK_TEXT_MAX.to_string()));
        assert!(CODEX_PEERS_NOTE.contains("9 minutes") && CODEX_PEERS_NOTE.contains("8000"));
    }
}
