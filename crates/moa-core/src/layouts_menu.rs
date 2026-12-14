//! `Ctrl-a L`: every layout in a tmux menu on the client that pressed it, built when asked,
//! as `layouts.json` changes while moa runs. The presets come first with `1` to `4`, then a
//! separator and your own with `5` to `9` (`layout::menu_order`); the current one is marked
//! `●`. A hand-written name that isn't one word is left out (the digit keys still reach it).
//! An entry carries its layout's name, never a position, and sends
//! `moa:layout NAME SESSION CLIENT` back when picked, which applies it as `layout.apply` does.

use crate::cockpit::run::switch;
use crate::effect::Effect;
use crate::layout::{PRESET_KEYS, check_name, current_layout, menu_order};
use crate::ops::layout::refreshed;
use crate::ops::term::Tell;
use crate::state::State;
use crate::tmux::cmd::{Cmd, MenuItem};
use crate::tmux::ids::{ClientName, TmuxSessionId};
use crate::tmux::link::Link;

/// The menu's title.
const TITLE: &str = " layouts ";

/// The layouts menu on `client`, which pressed `Ctrl-a L` in tmux session `session`, with
/// `layouts.json` read again first. With the link down nobody can be shown one (a key comes
/// over it, so it is up).
pub(crate) fn open(state: &mut State, session: TmuxSessionId, client: ClientName) -> Vec<Effect> {
    let Link::Up { conn, ctl, .. } = &state.tmux().link else {
        return Vec::new();
    };
    let (conn, ctl) = (*conn, ctl.clone());
    let mut fx: Vec<Effect> = refreshed(state).into_iter().collect();
    let current = current_layout(state);
    let mut items = Vec::new();
    let mut past_presets = false;
    for (name, key) in menu_order(state.layouts.names()) {
        // A hand-written name `layout.set` wouldn't save (a space or a control character in
        // it) can't come back in a `moa:layout` line, whose name is one word, and a newline
        // in it would have the whole menu refused: it is left out, and keeps its digit
        // (`Ctrl-a 5` to `9` and `moa layout apply` still reach it).
        if check_name(name).is_err() {
            continue;
        }
        // Your own follow the presets, after a line.
        if !past_presets && !PRESET_KEYS.contains(&name) {
            items.push(MenuItem::Separator);
            past_presets = true;
        }
        let mark = if name == current { "●" } else { " " };
        items.push(MenuItem::Pick {
            label: format!("{mark} {name}"),
            key: key.map(|k| k.to_string()),
            message: format!("moa:layout {name} {session} {}", client.0),
        });
    }
    fx.push(Effect::Tmux {
        conn,
        cmds: vec![Cmd::menu(&client, session, TITLE, &items, &ctl)],
        token: None,
    });
    fx
}

/// A menu entry picked on `client`: layout `name` applied, as `layout.apply` applies it, and
/// `client` told. A name `layouts.json` no longer has gets `layout.apply`'s refusal.
pub(crate) fn picked(state: &mut State, name: String, client: ClientName) -> Vec<Effect> {
    switch(state, Some(name), Tell::Notice(client))
}
