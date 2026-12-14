//! The `moa:` mailbox: what tmux key bindings, menu items and hooks send the core,
//! as `display-message` text that comes back as a `%message`.

use std::str::FromStr;

use super::ids::{ClientName, PaneId, TmuxSessionId, WindowId};
use crate::layout::check_name;

/// What a moa key or menu item asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyAction {
    Console,
    Tree,
    Plan,
    Agent,
    /// A sheet of the picker linked into your session (S9).
    Find,
    New,
    Terminal,
    /// The layouts menu: every layout, picked by name (`moa:layout`).
    Layouts,
    /// A layout by its digit, 1 to 9: the presets 1 to 4, your own 5 to 9
    /// (`layout::menu_order`).
    Layout(u8),
    Repair,
    /// A sheet of help linked into your session (S9).
    Help,
}

impl KeyAction {
    pub const ALL: [KeyAction; 19] = [
        KeyAction::Console,
        KeyAction::Tree,
        KeyAction::Plan,
        KeyAction::Agent,
        KeyAction::Find,
        KeyAction::New,
        KeyAction::Terminal,
        KeyAction::Layouts,
        KeyAction::Layout(1),
        KeyAction::Layout(2),
        KeyAction::Layout(3),
        KeyAction::Layout(4),
        KeyAction::Layout(5),
        KeyAction::Layout(6),
        KeyAction::Layout(7),
        KeyAction::Layout(8),
        KeyAction::Layout(9),
        KeyAction::Repair,
        KeyAction::Help,
    ];

    /// The word used in mailbox lines.
    pub fn word(self) -> String {
        match self {
            KeyAction::Console => "console".into(),
            KeyAction::Tree => "tree".into(),
            KeyAction::Plan => "plan".into(),
            KeyAction::Agent => "agent".into(),
            KeyAction::Find => "find".into(),
            KeyAction::New => "new".into(),
            KeyAction::Terminal => "terminal".into(),
            KeyAction::Layouts => "layouts".into(),
            KeyAction::Layout(n) => format!("layout-{n}"),
            KeyAction::Repair => "repair".into(),
            KeyAction::Help => "help".into(),
        }
    }

    pub fn from_word(w: &str) -> Option<KeyAction> {
        KeyAction::ALL.into_iter().find(|a| a.word() == w)
    }

    /// The key that triggers it, after moa's prefix. Not for `Find`: `[ui] picker` decides
    /// which key is `find`'s, so `keymap::ctrl_a` is the only source for its key and label
    /// (S8). A `Layout` outside 1 to 9 is no action, and has none.
    pub fn key(self) -> &'static str {
        match self {
            KeyAction::Console => "c",
            KeyAction::Tree => "t",
            KeyAction::Plan => "p",
            KeyAction::Agent => "g",
            KeyAction::Find => "/",
            KeyAction::New => "n",
            KeyAction::Terminal => "$",
            KeyAction::Layouts => "L",
            KeyAction::Layout(n) => {
                const DIGITS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
                usize::from(n)
                    .checked_sub(1)
                    .and_then(|i| DIGITS.get(i))
                    .copied()
                    .unwrap_or("")
            }
            KeyAction::Repair => "r",
            KeyAction::Help => "?",
        }
    }

    /// The menu text. Not for `Find`, as with [`key`](KeyAction::key), nor for a `Layout`
    /// outside 1 to 9.
    pub fn label(self) -> &'static str {
        match self {
            KeyAction::Console => "Console",
            KeyAction::Tree => "Sessions tree",
            KeyAction::Plan => "Big picture",
            KeyAction::Agent => "Agent spot",
            KeyAction::Find => "Find a session…",
            KeyAction::New => "New session…",
            KeyAction::Terminal => "Terminal here",
            KeyAction::Layouts => "Layouts…",
            KeyAction::Layout(1) => "Layout: cockpit",
            KeyAction::Layout(2) => "Layout: focus (agent)",
            KeyAction::Layout(3) => "Layout: classic",
            KeyAction::Layout(4) => "Layout: triage (status)",
            KeyAction::Layout(5) => "Layout 5 (your own)",
            KeyAction::Layout(6) => "Layout 6 (your own)",
            KeyAction::Layout(7) => "Layout 7 (your own)",
            KeyAction::Layout(8) => "Layout 8 (your own)",
            KeyAction::Layout(9) => "Layout 9 (your own)",
            KeyAction::Layout(_) => "",
            KeyAction::Repair => "Repair panels",
            KeyAction::Help => "Keys and help",
        }
    }
}

/// What a tmux hook reports.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HookMsg {
    PaneExited(PaneId),
    PaneDied(PaneId),
    Layout(WindowId),
    ClientAttached(ClientName),
    /// A client became its session's latest active one: the user is at it (D2).
    ClientActive(ClientName),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Mailbox {
    Key {
        action: KeyAction,
        /// `None` from a menu, which has no pane.
        pane: Option<PaneId>,
        session: TmuxSessionId,
        client: ClientName,
    },
    Hook(HookMsg),
    /// A layouts menu entry picked: apply layout `name` (`moa:layout NAME SESSION CLIENT`).
    Layout {
        name: String,
        session: TmuxSessionId,
        client: ClientName,
    },
    Prompt {
        token: u64,
        text: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MailboxError {
    /// Not a `moa:` line.
    NotMoa,
    /// A `moa:` line that doesn't parse.
    Bad,
}

fn id<T: FromStr>(s: &str) -> Result<T, MailboxError> {
    s.parse().map_err(|_| MailboxError::Bad)
}

fn client(s: &str) -> Result<ClientName, MailboxError> {
    if s.is_empty() {
        return Err(MailboxError::Bad);
    }
    Ok(ClientName(s.to_string()))
}

impl Mailbox {
    pub fn parse(message: &str) -> Result<Mailbox, MailboxError> {
        let rest = message.strip_prefix("moa:").ok_or(MailboxError::NotMoa)?;
        let (verb, rest) = rest.split_once(' ').ok_or(MailboxError::Bad)?;
        match verb {
            "key" => {
                let mut f = rest.splitn(4, ' ');
                let (Some(word), Some(pane), Some(session), Some(c)) =
                    (f.next(), f.next(), f.next(), f.next())
                else {
                    return Err(MailboxError::Bad);
                };
                Ok(Mailbox::Key {
                    action: KeyAction::from_word(word).ok_or(MailboxError::Bad)?,
                    pane: if pane == "-" { None } else { Some(id(pane)?) },
                    session: id(session)?,
                    client: client(c)?,
                })
            }
            // The name is one word (`check_name`); the client is last, as it may hold spaces.
            "layout" => {
                let mut f = rest.splitn(3, ' ');
                let (Some(name), Some(session), Some(c)) = (f.next(), f.next(), f.next()) else {
                    return Err(MailboxError::Bad);
                };
                check_name(name).map_err(|_| MailboxError::Bad)?;
                Ok(Mailbox::Layout {
                    name: name.to_string(),
                    session: id(session)?,
                    client: client(c)?,
                })
            }
            "hook" => {
                let (name, arg) = rest.split_once(' ').ok_or(MailboxError::Bad)?;
                Ok(Mailbox::Hook(match name {
                    "pane-exited" => HookMsg::PaneExited(id(arg)?),
                    "pane-died" => HookMsg::PaneDied(id(arg)?),
                    "layout" => HookMsg::Layout(id(arg)?),
                    "client-attached" => HookMsg::ClientAttached(client(arg)?),
                    "client-active" => HookMsg::ClientActive(client(arg)?),
                    _ => return Err(MailboxError::Bad),
                }))
            }
            "prompt" => {
                // tmux may trim the space after the token when the text is empty.
                let (token, text) = rest.split_once(' ').unwrap_or((rest, ""));
                // `u64::from_str` would accept a leading '+'.
                if !token.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(MailboxError::Bad);
                }
                // As tmux sent it: only 3.4 writes a typed `$` as `\$`, so the core, which
                // knows the version, takes it back (`prompt::typed`).
                Ok(Mailbox::Prompt {
                    token: id(token)?,
                    text: text.to_string(),
                })
            }
            _ => Err(MailboxError::Bad),
        }
    }
}
