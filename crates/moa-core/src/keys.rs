//! moa's keys, all taken here (L13): `$` opens a terminal, `n` asks for a new session's
//! folder and title, `c t p g` go to a panel, `1`–`9` apply layouts (`1`–`4` the presets,
//! `5`–`9` your own), `L` opens the layouts menu, `r` repairs, and `find` and `?` link the
//! picker's or help's sheet into your session (S9). Each answers the client that pressed it
//! with a notice.

use crate::cockpit::run::{CockpitOp, Select, queue, switch};
use crate::effect::Effect;
use crate::layout::{Leaf, PRESET_KEYS, menu_order};
use crate::layouts_menu;
use crate::op::OpError;
use crate::ops::layout::refreshed;
use crate::ops::term::{Tell, term_key, told};
use crate::panel::View;
use crate::prompt;
use crate::state::State;
use crate::tmux::ids::{ClientName, PaneId, TmuxSessionId};
use crate::tmux::mailbox::KeyAction;

/// What `key`, pressed in `pane` (none from a menu) of tmux session `session` by `client`,
/// does.
pub(crate) fn run(
    state: &mut State,
    key: KeyAction,
    pane: Option<PaneId>,
    session: TmuxSessionId,
    client: ClientName,
) -> Vec<Effect> {
    let tell = Some(Tell::Notice(client.clone()));
    let goto = |leaf| CockpitOp::Build {
        name: None,
        tell: tell.clone(),
        select: Select::Leaf(leaf),
    };
    let sheet = |view| CockpitOp::Sheet {
        view,
        session,
        client: client.clone(),
    };
    let op = match key {
        KeyAction::Terminal => return term_key(state, pane, client),
        KeyAction::New => return prompt::new_session(state, client),
        KeyAction::Layouts => return layouts_menu::open(state, session, client),
        KeyAction::Console => goto(Leaf::Panel(View::Console)),
        KeyAction::Tree => goto(Leaf::Panel(View::Tree)),
        KeyAction::Plan => goto(Leaf::Panel(View::Plan)),
        KeyAction::Agent => goto(Leaf::Agent),
        // `Ctrl-a 1` to `4`: the presets, in the spike's order.
        KeyAction::Layout(n @ 1..=4) => {
            let name = PRESET_KEYS[usize::from(n) - 1].to_string();
            return switch(state, Some(name), Tell::Notice(client));
        }
        KeyAction::Layout(n) => return own_layout(state, n, client),
        KeyAction::Repair => CockpitOp::Repair { tell: tell.clone() },
        KeyAction::Find => sheet(View::Picker),
        KeyAction::Help => sheet(View::Help),
    };
    queue(state, op)
}

/// `Ctrl-a 5` to `9`: your own layout on digit `n` (`layout::menu_order`), with
/// `layouts.json` read again first; with none there, `client` is told so.
fn own_layout(state: &mut State, n: u8, client: ClientName) -> Vec<Effect> {
    let mut fx: Vec<Effect> = refreshed(state).into_iter().collect();
    let name = menu_order(state.layouts.names())
        .into_iter()
        .find(|(_, key)| *key == Some(n))
        .map(|(name, _)| name.to_string());
    match name {
        Some(name) => fx.extend(switch(state, Some(name), Tell::Notice(client))),
        None => {
            let why =
                format!("no layout on {n}: your own layouts take 5 to 9, in layouts.json's order");
            fx.extend(told(state, Some(Tell::Notice(client)), Err(OpError(why))));
        }
    }
    fx
}
