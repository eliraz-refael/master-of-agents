//! tmux's vocabulary, with no IO: ids, notifications, the `moa:` mailbox, quoted
//! commands with an allow-list, the focus topology, the link's state, and the toasts.

pub mod cmd;
pub(crate) mod focus;
pub mod ids;
pub mod link;
pub mod mailbox;
pub mod notify;
pub mod panes;
pub mod status;
pub mod toast;
pub mod topology;
pub mod version;
