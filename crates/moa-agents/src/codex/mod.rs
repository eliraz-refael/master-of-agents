//! Codex's side of the agent seam: its hook payloads, normalized, and its launch flags.

pub mod launch;
pub mod normalize;

pub use launch::{EVENTS, launch_flags};
pub use normalize::{QUESTION_TOOL, REVIEWER_MODEL, normalize};
