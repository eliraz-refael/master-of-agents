//! Commands for tmux: the only way moa sends one, with an allow-list.

use std::path::Path;

use super::ids::{ClientName, PaneId, TmuxSessionId};

/// The commands moa sends, by canonical name (an alias like `set` is refused).
pub const ALLOWED: &[&str] = &[
    "display-message",
    "set-option",
    "set-hook",
    "show-options",
    "list-sessions",
    "list-panes",
    "list-clients",
    "new-session",
    "source-file",
    "command-prompt",
    "new-window",
    "kill-pane",
    "select-window",
    "select-pane",
    "swap-pane",
    "join-pane",
    "break-pane",
    "resize-pane",
    "respawn-pane",
    "rename-window",
    "resize-window",
    "run-shell",
    "link-window",
    "unlink-window",
    "send-keys",
    "set-buffer",
    "paste-buffer",
    "display-menu",
];

/// How a menu's title looks: moa's own menu and the layouts menu alike.
pub const MENU_TITLE_STYLE: &str = "#[align=centre fg=#88c0d0 bold]";

/// A command that must not be sent, with the reason.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
#[error("{0}")]
pub struct Refused(pub &'static str);

const NOT_ALLOWED: &str = "that isn't a command moa sends";
const NEEDS_B: &str = "command-prompt needs -b";
const PROMPT: &str = "command-prompt only sends moa:prompt back to moa";
const OWN_CONFIG: &str = "moa only sources its own config";
const NEEDS_D_P: &str = "new-window needs -d and -P";
const NEW_WINDOW_TARGET: &str = "new-window needs -t and =moa: or =_moa:";
const ENV_NEWLINE: &str = "a new window's environment can't hold a newline";
const ONE_PANE: &str = "kill-pane needs exactly one tab id";
const NEEDS_T: &str = "select-window and select-pane need -t and a tab id";
const SWAP: &str = "swap-pane needs -d and two tab ids";
const JOIN: &str = "join-pane needs -d, -h or -v, and two tab ids";
const BREAK: &str = "break-pane needs -d, a tab id, and =moa: or =_moa:";
const RESIZE: &str = "resize-pane needs a tab id, and -x or -y with a size";
const RESPAWN: &str = "respawn-pane needs -k, a tab id and a command";
const RESPAWN_ENV: &str = "a tab's environment can't hold a newline";
const RENAME: &str = "rename-window needs a tab id, then -- and a name";
const RENAME_FORMAT: &str = "rename-window's name must keep # literal (##)";
const RESIZE_WINDOW: &str = "resize-window needs -A and a tab id";
const WINDOW_SIZE: &str = "window-size is only unset, on a tab id's window";
const REAP: &str = "run-shell only runs true";
const LINK: &str = "link-window needs -s and a tab id, then -t and a session id with a colon";
const UNLINK: &str = "unlink-window needs -t and a session id with a window id";
const SEND_KEYS: &str = "send-keys sends only Ctrl-c or Enter to one pane";
const SET_BUFFER: &str = "set-buffer needs -b moa-ask-N or moa-send-N, then -- and the text";
const ASK_TEXT: &str = "an ask's text can't be empty or hold a control character";
const PASTE_BUFFER: &str = "paste-buffer needs -p -d, -b moa-ask-N or moa-send-N and a tab id";
const EMPTY_CHAIN: &str = "a chain needs at least one command";
const MENU: &str = "display-menu only sends moa: lines back to moa";

/// What a chain is called where a name is asked for (a log line). It is no tmux command.
const CHAIN: &str = "chain";

/// A line of a [`Cmd::menu`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MenuItem {
    /// A line between entries.
    Separator,
    /// An entry showing `label`, picked with `key`, one letter or digit (`None`: by the
    /// arrows alone), which sends `message`, a `moa:` line, back to moa's control client.
    Pick {
        label: String,
        key: Option<String>,
        message: String,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cmd {
    name: &'static str,
    args: Vec<String>,
    /// A chain's commands, run in order on one line; `None` for a plain command.
    parts: Option<Vec<Cmd>>,
}

impl Cmd {
    pub fn new(name: &'static str) -> Cmd {
        Cmd {
            name,
            args: Vec::new(),
            parts: None,
        }
    }

    /// The commands as one line, `a ; b ; …`. tmux runs them in order and skips the rest
    /// after one fails, so a later command never acts on a move that didn't happen. It is
    /// answered as one: `Ok` with no lines, or the first error's text. A chain inside a chain
    /// is its parts. Each part is checked, and an empty chain is refused.
    pub fn chain(cmds: Vec<Cmd>) -> Cmd {
        let mut parts = Vec::with_capacity(cmds.len());
        for c in cmds {
            match c.parts {
                Some(inner) => parts.extend(inner),
                None => parts.push(c),
            }
        }
        Cmd {
            name: CHAIN,
            args: Vec::new(),
            parts: Some(parts),
        }
    }

    /// The one `command-prompt` moa sends (S5): `label` in `client`'s status line, prefilled
    /// with `prefill`, whose answer comes back to the control client `ctl` as
    /// `moa:prompt TOKEN TEXT`. `-b` keeps the control client from waiting for the answer.
    /// tmux expands `label` and `prefill` as formats and with strftime, and splits `-I` on
    /// `,`: the caller passes no `#`, `%` or `,` in them. The template is in double quotes,
    /// because `%%%` escapes the answer for those (a `'` in it would be lost in single ones).
    pub fn prompt(
        client: &ClientName,
        label: &str,
        prefill: &str,
        ctl: &ClientName,
        token: u64,
    ) -> Cmd {
        Cmd::new("command-prompt")
            .args(["-b", "-t", client.0.as_str(), "-p", label, "-I", prefill])
            .arg(format!(
                "display-message -c {} -l \"moa:prompt {token} %%%\"",
                ctl.0
            ))
    }

    /// A menu on `client`, which shows tmux session `session`, titled `title` in moa's menu
    /// style and centred, of `items`; a picked entry sends its message back to the control
    /// client `ctl`. tmux 3.8 draws a menu over its target's window, which is otherwise the
    /// window of whoever sent it (moa's control client): the target is `session`, whose
    /// window `client` shows. Every text reaches tmux as written, through these readings,
    /// innermost first:
    ///
    /// 4. The entry's `display-message -l` sends its message literally, expanding nothing.
    /// 3. tmux's parser reads the picked entry's command: the message is one word ([`quote`]).
    /// 2. The menu expands its title, labels and commands as formats when it opens
    ///    ([`menu_literal`]). It then draws the title and labels as styled text, where a run
    ///    of `#` is half as many and `#[` starts a style: their `#` are doubled first
    ///    ([`literal_format`]).
    /// 1. tmux's parser reads this command: each argument one word ([`Cmd::line`]). `--` ends
    ///    its flags, so no label is read as one: a flag's value is expanded as a format.
    ///
    /// A label that starts with `-`, the first one too, shows greyed and can't be picked, as
    /// tmux has it.
    pub fn menu(
        client: &ClientName,
        session: TmuxSessionId,
        title: &str,
        items: &[MenuItem],
        ctl: &ClientName,
    ) -> Cmd {
        let drawn = |text: &str| menu_literal(&literal_format(text));
        let mut cmd = Cmd::new("display-menu").args([
            "-c".to_string(),
            client.0.clone(),
            "-t".to_string(),
            session.to_string(),
            "-T".to_string(),
            format!("{MENU_TITLE_STYLE}{}", drawn(title)),
            "-x".to_string(),
            "C".to_string(),
            "-y".to_string(),
            "C".to_string(),
            "--".to_string(),
        ]);
        for item in items {
            cmd = match item {
                // tmux's separator: an empty name, with no key or command.
                MenuItem::Separator => cmd.arg(""),
                MenuItem::Pick {
                    label,
                    key,
                    message,
                } => {
                    let send = Cmd::new("display-message").args(["-c", &ctl.0, "-l", message]);
                    cmd.args([
                        drawn(label),
                        key.clone().unwrap_or_default(),
                        menu_literal(&send.line()),
                    ])
                }
            };
        }
        cmd
    }

    /// Ctrl-c to `pane` (T7), which closing a terminal gently needs. Beside it, only an ask
    /// is ever typed into a pane: [`Cmd::set_buffer`], [`Cmd::paste_buffer`], then
    /// [`Cmd::enter`].
    pub fn interrupt(pane: PaneId) -> Cmd {
        Cmd::new("send-keys").args(["-t".to_string(), pane.to_string(), "C-c".to_string()])
    }

    /// An ask's text into the buffer `name` (`moa-ask-<id>`), or a `send`'s (`moa-send-<pane
    /// number>`), to paste. `--` keeps a text
    /// that starts with `-` from being read as flags, and [`quote`] keeps tmux's command
    /// parser from reading any of it; tmux expands no format in a buffer's text.
    pub fn set_buffer(name: &str, text: &str) -> Cmd {
        Cmd::new("set-buffer").args(["-b", name, "--", text])
    }

    /// The buffer `name` pasted into `pane` and deleted (`-d`). `-p` brackets the paste when
    /// the pane's program asked for that, so the text arrives as one paste, never as keys.
    pub fn paste_buffer(name: &str, pane: PaneId) -> Cmd {
        Cmd::new("paste-buffer").args([
            "-p".to_string(),
            "-d".to_string(),
            "-b".to_string(),
            name.to_string(),
            "-t".to_string(),
            pane.to_string(),
        ])
    }

    /// Enter to `pane`, which sends a pasted ask.
    pub fn enter(pane: PaneId) -> Cmd {
        Cmd::new("send-keys").args(["-t".to_string(), pane.to_string(), "Enter".to_string()])
    }

    /// A chain's commands; a plain command is its own one part.
    pub fn parts(&self) -> &[Cmd] {
        match &self.parts {
            Some(parts) => parts,
            None => std::slice::from_ref(self),
        }
    }

    /// Panics on a chain: its line is its parts', so an argument would be silently lost.
    pub fn arg(mut self, a: impl Into<String>) -> Cmd {
        assert!(self.parts.is_none(), "a chain takes no arguments");
        self.args.push(a.into());
        self
    }

    /// Panics on a chain, like [`Cmd::arg`].
    pub fn args<S: Into<String>>(mut self, a: impl IntoIterator<Item = S>) -> Cmd {
        assert!(self.parts.is_none(), "a chain takes no arguments");
        self.args.extend(a.into_iter().map(Into::into));
        self
    }

    pub fn name(&self) -> &str {
        self.name
    }

    pub fn argv(&self) -> &[String] {
        &self.args
    }

    /// The text to send: the name and the quoted arguments, or a chain's parts joined by
    /// ` ; `. Never holds a newline. A `;` in an argument is quoted, so it never splits one.
    pub fn line(&self) -> String {
        if let Some(parts) = &self.parts {
            let lines: Vec<String> = parts.iter().map(Cmd::line).collect();
            return lines.join(" ; ");
        }
        let mut line = self.name.to_string();
        for a in &self.args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        line
    }

    /// Whether this command runs other commands, each of which tmux answers with its own
    /// reply block over a control client. `source-file` and a chain do; the client sends a
    /// sentinel after it to find where its blocks end.
    pub fn nests(&self) -> bool {
        self.parts.is_some() || self.name == "source-file"
    }

    /// Where the format of this command's answer sits among its arguments: `-F`'s value for
    /// a listing or a `new-window`, or `display-message -p`'s message. `None` when it prints
    /// none, or when the format expands nothing (a ping's fixed text): tmux cuts only an
    /// expansion short.
    pub fn printed_format(&self) -> Option<usize> {
        if self.parts.is_some() {
            return None;
        }
        let (flags, first) = flags_of(self.name, &self.args);
        let at = match self.name {
            "list-sessions" | "list-panes" | "list-clients" => flags.get("-F").copied(),
            "new-window" if flags.contains_key("-P") => flags.get("-F").copied(),
            "display-message" if flags.contains_key("-p") => {
                (first + 1 == self.args.len()).then_some(first)
            }
            _ => None,
        }?;
        self.args.get(at)?.contains("#{").then_some(at)
    }

    /// Whether running this command again changes nothing: a listing or a `display-message
    /// -p`, which only ask.
    pub fn asks_only(&self) -> bool {
        match self.name {
            "list-sessions" | "list-panes" | "list-clients" => true,
            "display-message" => flags_of(self.name, &self.args).0.contains_key("-p"),
            _ => false,
        }
    }

    /// This command with argument `i` replaced by `a`. Panics on a chain, like [`Cmd::arg`].
    pub fn with_arg(&self, i: usize, a: impl Into<String>) -> Cmd {
        assert!(self.parts.is_none(), "a chain takes no arguments");
        let mut cmd = self.clone();
        cmd.args[i] = a.into();
        cmd
    }

    /// Whether moa may send this command: for a chain, whether it may send every part.
    pub fn check(&self) -> Result<(), Refused> {
        if let Some(parts) = &self.parts {
            if parts.is_empty() {
                return Err(Refused(EMPTY_CHAIN));
            }
            return parts.iter().try_for_each(Cmd::check);
        }
        if !ALLOWED.contains(&self.name) {
            return Err(Refused(NOT_ALLOWED));
        }
        match self.name {
            "command-prompt" => check_prompt(&self.args),
            "display-menu" => check_menu(&self.args),
            "source-file" => {
                let mut paths = self.args.iter().filter(|a| !a.starts_with('-')).peekable();
                if paths.peek().is_some() && paths.all(|p| is_own_config(p)) {
                    Ok(())
                } else {
                    Err(Refused(OWN_CONFIG))
                }
            }
            "new-window" => check_new_window(&self.args),
            // One pane, named by its id: never `-a`, never a target tmux would resolve.
            "kill-pane" => match self.args.as_slice() {
                [t, pane] if t == "-t" && is_pane_id(pane) => Ok(()),
                _ => Err(Refused(ONE_PANE)),
            },
            // The pane, by its id: its window, or the pane in it. A sheet's window is
            // selected in the session it is linked into, by both ids (S9).
            "select-window" | "select-pane" => match self.args.as_slice() {
                [t, pane] if t == "-t" && is_pane_id(pane) => Ok(()),
                [t, w] if self.name == "select-window" && t == "-t" && is_session_window(w) => {
                    Ok(())
                }
                _ => Err(Refused(NEEDS_T)),
            },
            // A sheet (S9): its pane's window linked into a user's session, at the next free
            // index (`$N:`), and unlinked from it by both ids. Never `-k`, which would kill
            // the window when it is linked nowhere else.
            "link-window" => match self.args.as_slice() {
                [s, pane, t, session] if s == "-s" && is_pane_id(pane) && t == "-t" => {
                    match session.strip_suffix(':') {
                        Some(id) if is_id(id, '$') => Ok(()),
                        _ => Err(Refused(LINK)),
                    }
                }
                _ => Err(Refused(LINK)),
            },
            "unlink-window" => match self.args.as_slice() {
                [t, w] if t == "-t" && is_session_window(w) => Ok(()),
                _ => Err(Refused(UNLINK)),
            },
            // The commands that move panes (L4) name panes by id and sessions exactly, so a
            // prefix never matches a stranger, and `-d` keeps the user's view where it is.
            "swap-pane" => match self.args.as_slice() {
                [d, s, a, t, b] if d == "-d" && s == "-s" && t == "-t" && panes(a, b) => Ok(()),
                _ => Err(Refused(SWAP)),
            },
            "join-pane" => match self.args.as_slice() {
                [d, hv, s, a, t, b]
                    if d == "-d"
                        && (hv == "-h" || hv == "-v")
                        && s == "-s"
                        && t == "-t"
                        && panes(a, b) =>
                {
                    Ok(())
                }
                _ => Err(Refused(JOIN)),
            },
            // Only to moa's own two sessions, by exact name; `-n` names the window literally.
            "break-pane" => match self.args.as_slice() {
                [d, s, a, t, to, rest @ ..]
                    if d == "-d"
                        && s == "-s"
                        && is_pane_id(a)
                        && t == "-t"
                        && (to == "=moa:" || to == "=_moa:")
                        && (rest.is_empty() || matches!(rest, [n, _] if n == "-n")) =>
                {
                    Ok(())
                }
                _ => Err(Refused(BREAK)),
            },
            "resize-pane" => match self.args.as_slice() {
                [t, a, xy, size]
                    if t == "-t"
                        && is_pane_id(a)
                        && (xy == "-x" || xy == "-y")
                        && is_size(size) =>
                {
                    Ok(())
                }
                _ => Err(Refused(RESIZE)),
            },
            "respawn-pane" => check_respawn(&self.args),
            // A rebuilt cockpit takes its session's size (L6): `-A`, the largest client's.
            "resize-window" => match self.args.as_slice() {
                [a, t, pane] if a == "-A" && t == "-t" && is_pane_id(pane) => Ok(()),
                _ => Err(Refused(RESIZE_WINDOW)),
            },
            // `resize-window` leaves the window's size fixed; unsetting it hands the window
            // back to the user's terminals. moa never sets it otherwise.
            "set-option" if option_name(&self.args) == Some("window-size") => {
                match self.args.as_slice() {
                    [w, u, t, pane, name]
                        if w == "-w"
                            && u == "-u"
                            && t == "-t"
                            && is_pane_id(pane)
                            && name == "window-size" =>
                    {
                        Ok(())
                    }
                    _ => Err(Refused(WINDOW_SIZE)),
                }
            }
            // A name is free text (an agent's title): after `--`, one that starts with `-` is
            // still a name, never flags. tmux expands it as a format, so it must have been
            // through [`literal_format`]: a lone `#` (`#(…)` runs a shell) is refused.
            "rename-window" => match self.args.as_slice() {
                [t, a, dashes, name] if t == "-t" && is_pane_id(a) && dashes == "--" => {
                    if name.replace("##", "").contains('#') {
                        Err(Refused(RENAME_FORMAT))
                    } else {
                        Ok(())
                    }
                }
                _ => Err(Refused(RENAME)),
            },
            // tmux 3.4 and 3.5 built with utempter can lose a pane's exit, and with it the
            // dead pane's line and `pane-died` (moa-tmux's `every_hook_reaches_the_mailbox`).
            // A job ending makes tmux reap: `true` is that job, and the only one moa runs.
            "run-shell" => match self.args.as_slice() {
                [t] if t == "true" => Ok(()),
                _ => Err(Refused(REAP)),
            },
            // Only Ctrl-c or Enter, to one pane by its id: no other key, no `-l` (literal
            // text). An ask's text goes through a buffer, pasted.
            "send-keys" => match self.args.as_slice() {
                [t, pane, key]
                    if t == "-t" && is_pane_id(pane) && (key == "C-c" || key == "Enter") =>
                {
                    Ok(())
                }
                _ => Err(Refused(SEND_KEYS)),
            },
            // An ask's or a send's buffer, by its name; the text after `--` is never a flag.
            "set-buffer" => match self.args.as_slice() {
                [b, name, dashes, text] if b == "-b" && is_ask_buffer(name) && dashes == "--" => {
                    if is_clean_text(text) {
                        Ok(())
                    } else {
                        Err(Refused(ASK_TEXT))
                    }
                }
                _ => Err(Refused(SET_BUFFER)),
            },
            // Bracketed (`-p`) and deleted once pasted (`-d`), into one pane by its id.
            "paste-buffer" => match self.args.as_slice() {
                [p, d, b, name, t, pane]
                    if p == "-p"
                        && d == "-d"
                        && b == "-b"
                        && is_ask_buffer(name)
                        && t == "-t"
                        && is_pane_id(pane) =>
                {
                    Ok(())
                }
                _ => Err(Refused(PASTE_BUFFER)),
            },
            _ => Ok(()),
        }
    }
}

/// The option a `set-option` names: its first word that is no flag and no `-t`'s target. A
/// value after it (an agent's title) is never taken for it.
fn option_name(args: &[String]) -> Option<&str> {
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "-t" => {
                words.next();
            }
            w if w.starts_with('-') => {}
            w => return Some(w),
        }
    }
    None
}

/// Both are pane ids.
fn panes(a: &str, b: &str) -> bool {
    is_pane_id(a) && is_pane_id(b)
}

/// A size `resize-pane` takes: cells (`12`) or a share of the window (`30%`).
fn is_size(s: &str) -> bool {
    let (digits, percent) = match s.strip_suffix('%') {
        Some(digits) => (digits, true),
        None => (s, false),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    // L1's sizes: cells from 1, a share of the window from 1 to 99 %.
    match digits.parse::<u16>() {
        Ok(n) if percent => (1..=99).contains(&n),
        Ok(n) => n >= 1,
        Err(_) => false,
    }
}

/// `respawn-pane -k -t %A [-c DIR] [-e K=V]… CMD…`: it kills what the pane runs (`-k`), so
/// the pane is named by its id, and it always says what runs next. No `-e` value holds a
/// newline, and the command's first word isn't one tmux would read as a flag.
fn check_respawn(args: &[String]) -> Result<(), Refused> {
    let [k, t, pane, rest @ ..] = args else {
        return Err(Refused(RESPAWN));
    };
    if k != "-k" || t != "-t" || !is_pane_id(pane) {
        return Err(Refused(RESPAWN));
    }
    let mut it = rest.iter();
    let first = loop {
        match it.next().map(String::as_str) {
            Some("-c") => {
                if it.next().is_none() {
                    return Err(Refused(RESPAWN));
                }
            }
            Some("-e") => match it.next() {
                Some(v) if v.contains(['\n', '\r']) => return Err(Refused(RESPAWN_ENV)),
                Some(_) => {}
                None => return Err(Refused(RESPAWN)),
            },
            other => break other,
        }
    };
    match first {
        Some(word) if !word.starts_with('-') => Ok(()),
        _ => Err(Refused(RESPAWN)),
    }
}

/// The flags of `name` before its first argument that isn't one, each with where its value
/// is (or where the flag is, for one that takes none), and where that first other argument
/// is. Only the commands moa sends that print a format are known; another's flags all
/// count as taking none.
fn flags_of<'a>(
    name: &str,
    args: &'a [String],
) -> (std::collections::BTreeMap<&'a str, usize>, usize) {
    let valued: &[&str] = match name {
        "new-window" => &["-c", "-e", "-F", "-n", "-t"],
        "display-message" => &["-c", "-d", "-t"],
        "list-sessions" | "list-panes" | "list-clients" => &["-F", "-f", "-t"],
        _ => &[],
    };
    let mut flags = std::collections::BTreeMap::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match a.as_str() {
            f if valued.contains(&f) => {
                flags.insert(f, i + 1);
                i += 2;
            }
            f if f.starts_with('-') && f.len() > 1 && f != "--" => {
                flags.insert(f, i);
                i += 1;
            }
            _ => break,
        }
    }
    (flags, i.min(args.len()))
}

/// `new-window`'s flags, read up to the command it runs: `-d` (the user's view stays put)
/// and `-P` (it says which pane) are both there, every `-t` names one of moa's sessions
/// exactly (`=moa:` or `=_moa:`, so a prefix never matches a stranger's), and no `-e` value
/// holds a newline. The command's own arguments are quoted like any other. With no command
/// the window runs the user's shell: a terminal.
fn check_new_window(args: &[String]) -> Result<(), Refused> {
    let (mut detached, mut prints, mut target) = (false, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-d" => detached = true,
            "-P" => prints = true,
            "-a" | "-b" | "-k" | "-S" => {}
            "-t" => match it.next().map(String::as_str) {
                Some("=moa:" | "=_moa:") => target = true,
                _ => return Err(Refused(NEW_WINDOW_TARGET)),
            },
            "-c" | "-F" | "-n" => {
                it.next();
            }
            "-e" => {
                if it.next().is_some_and(|v| v.contains(['\n', '\r'])) {
                    return Err(Refused(ENV_NEWLINE));
                }
            }
            // The command it runs.
            _ => break,
        }
    }
    if !(detached && prints) {
        return Err(Refused(NEEDS_D_P));
    }
    if !target {
        return Err(Refused(NEW_WINDOW_TARGET));
    }
    Ok(())
}

/// `command-prompt` only as [`Cmd::prompt`] builds it: `-b`, and `-t`, `-p` and `-I` each
/// with its value, each once, then one template that sends the answer back to a control
/// client as `moa:prompt`. A `-b` that is another flag's value doesn't count: a prompt
/// without one would freeze the control client until it is answered.
fn check_prompt(args: &[String]) -> Result<(), Refused> {
    let mut flags: Vec<&str> = Vec::new();
    let mut rest = args;
    loop {
        match rest {
            [b, tail @ ..] if b == "-b" => {
                flags.push("-b");
                rest = tail;
            }
            [f, _, tail @ ..] if matches!(f.as_str(), "-t" | "-p" | "-I") => {
                flags.push(f.as_str());
                rest = tail;
            }
            _ => break,
        }
    }
    if !flags.contains(&"-b") {
        return Err(Refused(NEEDS_B));
    }
    // Each flag once: a repeat leaves the sorted list longer than this.
    flags.sort_unstable();
    match rest {
        [template] if flags == ["-I", "-b", "-p", "-t"] && is_answer_template(template) => Ok(()),
        _ => Err(Refused(PROMPT)),
    }
}

/// `display-menu` only as [`Cmd::menu`] builds it: `-c` with a client, `-t` with a session
/// id, `-T` with a title in moa's menu style, `-x C -y C`, `--`, then at least one entry,
/// each a separator (`""`) or a label, a key (none, or one letter or digit) and a command
/// that sends a `moa:` line to a control client, literally. The title, labels and commands
/// expand to themselves ([`is_menu_literal`]): the menu expands them as formats, where
/// `#(…)` runs a shell. `--` keeps a label from being read as a flag, whose value would be
/// expanded too.
fn check_menu(args: &[String]) -> Result<(), Refused> {
    let refused = Err(Refused(MENU));
    let [c, client, t, session, rest @ ..] = args else {
        return refused;
    };
    let [tt, title, x, xc, y, yc, dashes, items @ ..] = rest else {
        return refused;
    };
    let mut items = items;
    let head = c == "-c"
        && t == "-t"
        && session.parse::<TmuxSessionId>().is_ok()
        && tt == "-T"
        && x == "-x"
        && xc == "C"
        && y == "-y"
        && yc == "C"
        && dashes == "--";
    let title_ok = title
        .strip_prefix(MENU_TITLE_STYLE)
        .is_some_and(is_menu_literal);
    if !head || client.is_empty() || !title_ok || items.is_empty() {
        return refused;
    }
    while let [label, rest @ ..] = items {
        items = match rest {
            _ if label.is_empty() => rest,
            [key, command, rest @ ..]
                if is_menu_literal(label) && is_menu_key(key) && is_menu_command(command) =>
            {
                rest
            }
            _ => return refused,
        };
    }
    Ok(())
}

/// A menu entry's key: none (`""`), or one ASCII letter or digit.
fn is_menu_key(key: &str) -> bool {
    key.is_empty() || (key.len() == 1 && key.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// `s` written so a menu's format expansion gives it back: each run of `#` doubled, as
/// [`literal_format`] does, except a run before `[`, which tmux leaves as it is (for `#[…]`
/// styles, drawn later), and so is left as it is here.
fn menu_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = 0;
    for c in s.chars() {
        if c == '#' {
            run += 1;
            continue;
        }
        let hashes = if c == '[' { run } else { 2 * run };
        out.extend(std::iter::repeat_n('#', hashes));
        out.push(c);
        run = 0;
    }
    out.extend(std::iter::repeat_n('#', 2 * run));
    out
}

/// Whether a menu's format expansion of `s` runs nothing and expands nothing, as with
/// [`menu_literal`]'s: every run of `#` is of even length, or stands before `[`.
fn is_menu_literal(s: &str) -> bool {
    let mut run = 0;
    for c in s.chars() {
        if c == '#' {
            run += 1;
            continue;
        }
        if c != '[' && run % 2 == 1 {
            return false;
        }
        run = 0;
    }
    run % 2 == 0
}

/// A menu entry's command as [`Cmd::menu`] writes it: `display-message -c CTL -l TEXT`, which
/// the menu expands to itself, where `CTL` is one bare word and `TEXT` one word that starts
/// `moa:`.
fn is_menu_command(command: &str) -> bool {
    if !is_menu_literal(command) {
        return false;
    }
    // Neither `CTL` (bare) nor the quoting holds a `#`: the words are read as written.
    let Some((ctl, text)) = command
        .strip_prefix("display-message -c ")
        .and_then(|rest| rest.split_once(" -l "))
    else {
        return false;
    };
    !ctl.is_empty()
        && ctl.chars().all(is_bare)
        && one_word(text).is_some_and(|t| t.starts_with("moa:"))
}

/// The text of `w` if tmux's parser reads it as one word written as [`quote`] writes one with
/// no newline: bare, or in single quotes with each `'` written `'\''`.
fn one_word(w: &str) -> Option<String> {
    if !w.is_empty() && w.chars().all(is_bare) {
        return Some(w.to_string());
    }
    let inner = w.strip_prefix('\'')?.strip_suffix('\'')?;
    let pieces: Vec<&str> = inner.split(r"'\''").collect();
    pieces
        .iter()
        .all(|p| !p.contains(['\'', '\n', '\r']))
        .then(|| pieces.join("'"))
}

/// `display-message -c NAME -l "moa:prompt DIGITS %%%"`, with a client name tmux's parser
/// reads as one bare word. The name holds no `%`: tmux puts the answer, unescaped, in place
/// of every `%1` and the first `%%` of a template, so a `%` there could run what is typed.
fn is_answer_template(t: &str) -> bool {
    let Some((name, rest)) = t
        .strip_prefix("display-message -c ")
        .and_then(|t| t.split_once(" -l \"moa:prompt "))
    else {
        return false;
    };
    let Some(token) = rest.strip_suffix(" %%%\"") else {
        return false;
    };
    !name.is_empty()
        && name.chars().all(|c| c != '%' && is_bare(c))
        && !token.is_empty()
        && token.bytes().all(|b| b.is_ascii_digit())
}

/// A pane id as tmux prints it: `%` and digits.
fn is_pane_id(s: &str) -> bool {
    is_id(s, '%')
}

/// An id as tmux prints it: `prefix` and digits.
fn is_id(s: &str, prefix: char) -> bool {
    s.strip_prefix(prefix).is_some_and(is_digits)
}

/// An ask's buffer name, `moa-ask-` and digits, or a send's, `moa-send-` and digits.
fn is_ask_buffer(s: &str) -> bool {
    ["moa-ask-", "moa-send-"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(is_digits))
}

/// One or more ASCII digits, and nothing else.
pub(crate) fn is_digits(d: &str) -> bool {
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

/// An ask's text as cleaning leaves it (A2): not empty, and no control character but `\n`
/// and `\t`. A backstop: an `ESC[201~` would end the bracketed paste early.
fn is_clean_text(t: &str) -> bool {
    !t.is_empty() && !t.chars().any(crate::text::is_unpastable)
}

/// A window in a session, by both ids: `$N:@N`.
fn is_session_window(s: &str) -> bool {
    s.split_once(':')
        .is_some_and(|(session, window)| is_id(session, '$') && is_id(window, '@'))
}

/// An absolute path to a file named exactly `moa.tmux`, with no glob characters.
fn is_own_config(p: &str) -> bool {
    let path = Path::new(p);
    path.is_absolute()
        && !p.contains(['*', '?', '['])
        && path.file_name().is_some_and(|f| f == "moa.tmux")
}

/// A value tmux expands as a format after parsing (a `new-window` `-n` name or `-c`
/// folder), kept literal: every `#` doubled, so `#S`, `#{…}` and `#(…)` are just text.
/// [`quote`] guards only the command parser. moa-tmux's `conf.rs` doubles `#` the same way.
pub fn literal_format(s: &str) -> String {
    s.replace('#', "##")
}

fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_@%:=.,/+-".contains(c)
}

/// Quote one argument for tmux's command parser. Safe words go bare. Anything else is
/// single-quoted, `'` is written `'\''`, and a newline or CR is a double-quoted piece.
pub fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.chars().all(is_bare) {
        return s.to_string();
    }
    let mut out = String::new();
    let mut open = false;
    for c in s.chars() {
        match c {
            '\n' | '\r' => {
                if open {
                    out.push('\'');
                    open = false;
                }
                out.push_str(if c == '\n' { r#""\n""# } else { r#""\r""# });
            }
            _ => {
                if !open {
                    out.push('\'');
                    open = true;
                }
                if c == '\'' {
                    out.push_str(r"'\''");
                } else {
                    out.push(c);
                }
            }
        }
    }
    if open {
        out.push('\'');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_window(flags: &[&str]) -> Cmd {
        Cmd::new("new-window")
            .args(flags.iter().copied())
            .args(["-n", "x", "-c", "/w", "-t", "=moa:"])
            .args(["/opt/claude", "--name", "-d", "-P"])
    }

    #[test]
    fn literal_format_doubles_every_hash() {
        assert_eq!(literal_format("plain"), "plain");
        assert_eq!(literal_format("#S #(x) #{a} ##"), "##S ##(x) ##{a} ####");
    }

    #[test]
    fn new_window_needs_d_and_p() {
        assert_eq!(new_window(&["-d", "-P"]).check(), Ok(()));
        assert_eq!(new_window(&["-P", "-F", "x", "-d"]).check(), Ok(()));
        // `-d` and `-P` after the command it runs are the command's own words.
        for flags in [&["-d"][..], &["-P"], &[]] {
            assert_eq!(
                new_window(flags).check(),
                Err(Refused("new-window needs -d and -P")),
                "{flags:?}"
            );
        }
        for value in ["A=b\nc", "A=b\rc"] {
            assert_eq!(
                new_window(&["-d", "-P", "-e", value]).check(),
                Err(Refused("a new window's environment can't hold a newline"))
            );
        }
        // A newline in the command's own arguments is quoted, as any argument is.
        let cmd = new_window(&["-d", "-P"]).arg("two\nlines");
        assert_eq!(cmd.check(), Ok(()));
        assert!(
            cmd.line().ends_with(r#"'two'"\n"'lines'"#),
            "{}",
            cmd.line()
        );
    }

    #[test]
    fn kill_pane_needs_one_pane_id() {
        let kill = |args: &[&str]| Cmd::new("kill-pane").args(args.iter().copied()).check();
        assert_eq!(kill(&["-t", "%3"]), Ok(()));
        for args in [
            &[][..],
            &["-t", "moa"],
            &["-a", "-t", "%3"],
            &["-t", "%3x"],
            &["-t", "%"],
            &["-t", "%3", "-a"],
        ] {
            assert_eq!(
                kill(args),
                Err(Refused("kill-pane needs exactly one tab id")),
                "{args:?}"
            );
        }
    }

    #[test]
    fn select_needs_a_target() {
        for name in ["select-window", "select-pane"] {
            assert_eq!(Cmd::new(name).args(["-t", "%3"]).check(), Ok(()), "{name}");
            for args in [&[][..], &["-t"], &["-Z"]] {
                assert_eq!(
                    Cmd::new(name).args(args.iter().copied()).check(),
                    Err(Refused(
                        "select-window and select-pane need -t and a tab id"
                    )),
                    "{name} {args:?}"
                );
            }
        }
    }

    /// A chain's line is its parts', so an argument given to the chain itself would be lost:
    /// that is a bug in the caller, in every build.
    #[test]
    #[should_panic(expected = "a chain takes no arguments")]
    fn a_chain_takes_no_argument() {
        let _ = Cmd::chain(vec![Cmd::new("select-pane").args(["-t", "%1"])]).arg("-Z");
    }

    #[test]
    #[should_panic(expected = "a chain takes no arguments")]
    fn a_chain_takes_no_arguments() {
        let _ = Cmd::chain(vec![Cmd::new("select-pane").args(["-t", "%1"])]).args(["-Z"]);
    }

    #[test]
    fn a_terminal_window_has_no_command() {
        let cmd = Cmd::new("new-window").args(["-d", "-P", "-F", "x", "-n", "t", "-t", "=_moa:"]);
        assert_eq!(cmd.check(), Ok(()));
        let cmd = Cmd::new("new-window").args(["-d", "-P", "-c", "/w", "-t", "=moa:"]);
        assert_eq!(cmd.check(), Ok(()));
    }

    #[test]
    fn interrupt_is_send_keys_c_c_to_one_pane() {
        let cmd = Cmd::interrupt(PaneId(7));
        assert_eq!(cmd.name(), "send-keys");
        assert_eq!(cmd.argv(), ["-t", "%7", "C-c"]);
        assert_eq!(cmd.line(), "send-keys -t %7 C-c");
        assert_eq!(cmd.check(), Ok(()));
    }

    #[test]
    fn send_keys_refuses_any_other_shape() {
        let text = "send-keys sends only Ctrl-c or Enter to one pane";
        let send = |args: &[&str]| Cmd::new("send-keys").args(args.iter().copied()).check();
        for args in [
            &["-t", "%7", "C-d"][..],
            &["-t", "%7", "ls", "Enter"],
            &["-t", "%7", "Enter", "Enter"],
            &["-t", "%7", "-l", "Enter"],
            &["-t", "=moa:", "Enter"],
            &["-t", "%7", "-l", "C-c"],
            &["-l", "-t", "%7", "C-c"],
            &["-t", "%7", "%8", "C-c"],
            &["-t", "%7", "-t", "%8", "C-c"],
            &["-t", "=moa:", "C-c"],
            &["-t", "$1", "C-c"],
            &["-t", "%7", "C-c", "C-c"],
            &["-t", "%7", "C-c", "x"],
            &["-t", "%7"],
            &["C-c"],
            &[],
        ] {
            assert_eq!(send(args), Err(Refused(text)), "{args:?}");
        }
    }

    /// Typing an ask (A5): the text into a buffer named for the ask, pasted bracketed into
    /// one pane by its id and deleted, then Enter. Nothing else of the kind passes.
    #[test]
    fn typing_commands_check() {
        let set = Cmd::set_buffer("moa-ask-12", "-a; #{pane_id} $(x)\n");
        assert_eq!(set.name(), "set-buffer");
        assert_eq!(
            set.argv(),
            ["-b", "moa-ask-12", "--", "-a; #{pane_id} $(x)\n"]
        );
        assert_eq!(set.check(), Ok(()));
        let paste = Cmd::paste_buffer("moa-ask-12", PaneId(7));
        assert_eq!(paste.line(), "paste-buffer -p -d -b moa-ask-12 -t %7");
        assert_eq!(paste.check(), Ok(()));
        let enter = Cmd::enter(PaneId(7));
        assert_eq!(enter.line(), "send-keys -t %7 Enter");
        assert_eq!(enter.check(), Ok(()));
        assert_eq!(Cmd::set_buffer("moa-ask-1", "\t\n").check(), Ok(()));
        // A send's buffer is named for its tab.
        assert_eq!(Cmd::set_buffer("moa-send-7", "go").check(), Ok(()));
        assert_eq!(Cmd::paste_buffer("moa-send-7", PaneId(7)).check(), Ok(()));
        // A backstop behind the ask's cleaning: an empty text, or one with a control
        // character other than `\n` and `\t`, is refused.
        let unclean = "an ask's text can't be empty or hold a control character";
        for text in [
            "",
            "\x1b[201~",
            "a\rb",
            "a\0b",
            "\x07",
            "\x7f",
            "\u{9b}201~",
        ] {
            assert_eq!(
                Cmd::set_buffer("moa-ask-1", text).check(),
                Err(Refused(unclean)),
                "{text:?}"
            );
        }

        let set_text = "set-buffer needs -b moa-ask-N or moa-send-N, then -- and the text";
        let set = |args: &[&str]| Cmd::new("set-buffer").args(args.iter().copied()).check();
        for args in [
            &["-b", "other", "x"][..],
            &["-b", "other", "--", "x"],
            &["-b", "moa-ask-", "--", "x"],
            &["-b", "moa-ask-1x", "--", "x"],
            &["-b", "moa-send-", "--", "x"],
            &["-b", "moa-send-%7", "--", "x"],
            &["-b", "moa-ask-12", "x"],
            &["-a", "-b", "moa-ask-12", "--", "x"],
            &["-w", "-b", "moa-ask-12", "--", "x"],
            &["-b", "moa-ask-12", "--", "x", "y"],
            &["-b", "moa-ask-12", "--"],
            &["--", "x"],
            &["x"],
            &[],
        ] {
            assert_eq!(set(args), Err(Refused(set_text)), "{args:?}");
        }
        let paste_text = "paste-buffer needs -p -d, -b moa-ask-N or moa-send-N and a tab id";
        let paste = |args: &[&str]| Cmd::new("paste-buffer").args(args.iter().copied()).check();
        for args in [
            &["-d", "-b", "moa-ask-12", "-t", "%7"][..],
            &["-p", "-b", "moa-ask-12", "-t", "%7"],
            &["-p", "-d", "-b", "other", "-t", "%7"],
            &["-p", "-d", "-b", "moa-ask-12", "-t", "=moa:"],
            &["-p", "-d", "-b", "moa-ask-12"],
            &["-p", "-d", "-r", "-b", "moa-ask-12", "-t", "%7"],
            &["-p", "-d", "-s", "x", "-b", "moa-ask-12", "-t", "%7"],
            &["-p", "-d", "-b", "moa-ask-12", "-t", "%7", "-t", "%8"],
            &[],
        ] {
            assert_eq!(paste(args), Err(Refused(paste_text)), "{args:?}");
        }
    }

    /// The format tmux prints an answer in is found where tmux reads it: `-F`'s value
    /// before a new window's command (whose own `-F` is its own), or `display-message -p`'s
    /// message. A fixed text expands nothing and is left alone.
    #[test]
    fn printed_format_is_found_where_tmux_reads_it() {
        let f = "#{pane_id}";
        let cases: Vec<(Cmd, Option<usize>)> = vec![
            (Cmd::new("list-panes").args(["-a", "-F", f]), Some(2)),
            (Cmd::new("list-sessions").args(["-F", f]), Some(1)),
            (Cmd::new("list-clients").args(["-F", "#{a} #{b}"]), Some(1)),
            (Cmd::new("list-clients").args(["-F"]), None),
            (Cmd::new("list-panes").args(["-a"]), None),
            (new_window(&["-d", "-P", "-F", f]), Some(3)),
            (new_window(&["-d", "-P"]).args(["-F", f]), None),
            (new_window(&["-d", "-F", f]), None),
            (
                Cmd::new("display-message").args(["-p", "-t", "%5", f]),
                Some(3),
            ),
            (Cmd::new("display-message").args(["-p", f]), Some(1)),
            (Cmd::new("display-message").args(["-p", "moa:ping"]), None),
            (Cmd::new("display-message").args(["-p", "-t", "%5"]), None),
            (
                Cmd::new("display-message").args(["-c", "c1", "-d", "4000", "-l", f]),
                None,
            ),
            (Cmd::new("show-options").args(["-gqv", "@moa_ctl"]), None),
            (
                Cmd::chain(vec![Cmd::new("list-panes").args(["-F", f])]),
                None,
            ),
        ];
        for (cmd, at) in cases {
            assert_eq!(cmd.printed_format(), at, "{}", cmd.line());
        }
        let marked = Cmd::new("list-panes")
            .args(["-a", "-F", f])
            .with_arg(2, "<#{pane_id}>");
        assert_eq!(marked.argv(), ["-a", "-F", "<#{pane_id}>"]);
    }

    #[test]
    fn only_a_listing_or_a_printed_message_asks_only() {
        assert!(Cmd::new("list-panes").args(["-a", "-F", "x"]).asks_only());
        assert!(Cmd::new("display-message").args(["-p", "x"]).asks_only());
        assert!(
            !Cmd::new("display-message")
                .args(["-c", "c1", "x"])
                .asks_only()
        );
        assert!(!new_window(&["-d", "-P", "-F", "x"]).asks_only());
        assert!(!Cmd::chain(vec![Cmd::new("list-panes")]).asks_only());
    }
}
