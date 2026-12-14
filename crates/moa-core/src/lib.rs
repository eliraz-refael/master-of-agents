//! Plain types and pure logic shared by every moa crate. No IO.

pub mod activity;
pub mod asks;
pub mod caffeinate;
pub mod central;
pub mod change;
pub mod cockpit;
pub mod config;
pub mod config_reload;
pub mod console;
pub mod conversations;
mod core;
pub mod due;
pub mod effect;
pub mod folders;
pub mod hook;
mod hooks;
pub mod keymap;
mod keys;
pub mod layout;
mod layouts_menu;
pub mod live;
pub mod model;
pub mod names;
pub mod op;
mod ops;
pub mod panel;
pub mod peers;
pub mod prompt;
pub mod publish;
mod reconcile;
pub mod route;
pub mod sleep;
pub mod stalled;
pub mod state;
pub mod terminals;
pub mod text;
pub mod time;
pub mod tmux;
pub mod upgrade;
mod wake;

pub use crate::core::handle;
pub use effect::{Effect, Input};
#[doc(hidden)]
pub use reconcile::{ServerRule, on_this_server};
pub use state::State;
pub use time::{Now, TimeError, UtcMs};
