//! Codex's side of the agent seam: its hook payloads, normalized.

pub mod normalize;

pub use normalize::{QUESTION_TOOL, REVIEWER_MODEL, normalize};
