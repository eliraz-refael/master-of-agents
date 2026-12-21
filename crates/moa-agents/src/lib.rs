//! What moa knows about the agents it runs. Std only: no IO beyond file existence checks and
//! the trust read, which reads one file, except the host of moa's own agent (feature `acp`).

use moa_core::hook::{HookEnvelope, HookLine};
use moa_core::model::AgentKind;

#[cfg(feature = "acp")]
pub mod acp;
mod argv;
pub mod claude;
pub mod codex;
mod envelope;

/// Turns one hook line into an envelope by its agent's rules. `None` means the line is not
/// for the core.
pub fn normalize(line: &HookLine) -> Option<HookEnvelope> {
    match line.agent {
        AgentKind::Claude => claude::normalize(line, &claude::last_assistant_text),
        AgentKind::Codex => codex::normalize(line),
    }
}
