//! Codex's side of the agent seam: its hook payloads, normalized, and its launch flags.

pub mod agent;
pub mod launch;
pub mod normalize;
pub mod trust;

pub use agent::pane_agent;
pub use launch::{EVENTS, launch_flags};
pub use normalize::{QUESTION_TOOL, REVIEWER_MODEL, normalize};
pub use trust::trust;
