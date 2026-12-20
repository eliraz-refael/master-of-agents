//! Panels: the clients that draw a view in a tab's pane. Each tells the core which pane it
//! is and which view it shows (`ui.panel`), and which folder its selection is in
//! (`ui.here`). The registry lives in the core's memory, by connection. A pane moa tagged
//! with `@moa_view` shows that view, whatever the panel asked for (L8).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cockpit::run::reap_nudge;
use crate::cockpit::{HIDDEN, spawn_tags};
use crate::effect::{Effect, Publish, TmuxToken};
use crate::model::UnknownValue;
use crate::op::{ConnId, Done, OpError, ReqId};
use crate::publish::Topic;
use crate::state::State;
use crate::tmux::ids::PaneId;
use crate::tmux::link::{Link, TmuxState};
use crate::tmux::topology::Topology;
use crate::tmux::version;

/// What a panel shows.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum View {
    Console,
    Tree,
    Plan,
    Status,
    Today,
    Activity,
    Projects,
    Picture,
    Picker,
    // Every terminal: what's running, when you last touched it (5d).
    Terms,
    EmptySlot,
    Help,
    Setup,
    // A new session in a new git worktree: the project and one name (a popup).
    Worktree,
    // Today's plan: moa's draft to start the day with, or the plan accepted (a popup).
    Day,
}

impl View {
    pub const ALL: &'static [View] = &[
        View::Console,
        View::Tree,
        View::Plan,
        View::Status,
        View::Today,
        View::Activity,
        View::Projects,
        View::Picture,
        View::Picker,
        View::Terms,
        View::EmptySlot,
        View::Help,
        View::Setup,
        View::Worktree,
        View::Day,
    ];

    /// The view's name, as the wire and `moa panel` spell it.
    pub fn word(self) -> &'static str {
        match self {
            View::Console => "console",
            View::Tree => "tree",
            View::Plan => "plan",
            View::Status => "status",
            View::Today => "today",
            View::Activity => "activity",
            View::Projects => "projects",
            View::Picture => "picture",
            View::Picker => "picker",
            View::Terms => "terms",
            View::EmptySlot => "empty-slot",
            View::Help => "help",
            View::Setup => "setup",
            View::Worktree => "worktree",
            View::Day => "day",
        }
    }

    /// The title on the panel's frame: the spike's `LABELS`, the picker's, help's (S10) and
    /// the new-worktree popup's, else the word.
    pub fn label(self) -> &'static str {
        match self {
            View::Console => "◆ moa",
            View::Tree => "▤ sessions",
            View::Plan => "◷ big picture",
            View::Today => "☀ today",
            View::Activity => "≡ activity",
            View::Projects => "▦ projects",
            View::Status => "◉ status",
            View::Picture => "◫ picture",
            View::EmptySlot => "○ agent spot",
            View::Picker => "find a session",
            View::Terms => "⌨ terminals",
            View::Help => "keys and help",
            View::Worktree => "new worktree",
            View::Day => "☀ today",
            View::Setup => self.word(),
        }
    }

    /// Whether moa shows the view as a sheet (S9): one panel, parked, whose tab is linked
    /// into your session while it is open. No layout holds one, and a build never takes one.
    pub fn is_sheet(self) -> bool {
        matches!(self, View::Picker | View::Help)
    }

    /// Whether the view opens in a tmux popup (S8): the picker, help, the terminals view and
    /// the new-worktree form and the day's plan.
    pub fn is_popup(self) -> bool {
        matches!(
            self,
            View::Picker | View::Help | View::Terms | View::Worktree | View::Day
        )
    }

    /// Whether the panel draws its own frame: the spike's `FRAMED`, plus the picker, help,
    /// setup (S11), the new-worktree form and the day's plan.
    pub fn framed(self) -> bool {
        matches!(
            self,
            View::Console
                | View::Tree
                | View::Plan
                | View::Today
                | View::Activity
                | View::Projects
                | View::Status
                | View::Picker
                | View::Terms
                | View::Help
                | View::Setup
                | View::Worktree
                | View::Day
        )
    }
}

impl FromStr for View {
    type Err = UnknownValue;
    fn from_str(s: &str) -> Result<Self, UnknownValue> {
        View::ALL
            .iter()
            .copied()
            .find(|v| v.word() == s)
            .ok_or(UnknownValue { what: "view" })
    }
}

impl fmt::Display for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// moa's inbox (`Ctrl-a i`, and the tree's moa row): the console's popup size, as
/// `display-popup` takes it.
pub const INBOX_SIZE: &str = "-w 70% -h 70%";

/// moa's inbox's popup title.
pub const INBOX_TITLE: &str = "moa";

/// The new-worktree popup's size, as `display-popup` takes it.
pub const WORKTREE_SIZE: &str = "-w 70% -h 50%";

/// The new-worktree popup's title.
pub const WORKTREE_TITLE: &str = "⑂ new worktree";

/// The day popup's size, as `display-popup` takes it.
pub const DAY_SIZE: &str = "-w 70% -h 60%";

/// The day popup's title.
pub const DAY_TITLE: &str = "☀ today";

/// Help's popup width, in columns: the spike's help, whose widest line it fits (S10).
pub const HELP_WIDTH: u16 = 84;

/// How moa opens a view's popup.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Popup {
    /// Its size, as `display-popup` takes it (`-w` and `-h`). Help's is its widest: a
    /// terminal narrower than [`HELP_WIDTH`] gets the whole width.
    pub size: String,
    /// Its title, before [`popup_title`] dresses it.
    pub title: &'static str,
    /// What `couldn't open …` calls it.
    pub what: &'static str,
}

/// The popup moa opens for `view` (a `Ctrl-a` key, a menu item, a panel's key); `None` for a
/// view moa never opens in a popup.
pub fn popup_of(view: View) -> Option<Popup> {
    let (size, title, what) = match view {
        View::Picker => ("-w 80% -h 70%".into(), "⌕ find a session", "the picker"),
        View::Terms => ("-w 80% -h 70%".into(), "⌨ terminals", "the terminals view"),
        View::Console => (INBOX_SIZE.into(), INBOX_TITLE, "moa's inbox"),
        View::Worktree => (
            WORKTREE_SIZE.into(),
            WORKTREE_TITLE,
            "the new-worktree popup",
        ),
        View::Day => (DAY_SIZE.into(), DAY_TITLE, "the day's plan"),
        View::Help => (format!("-w {HELP_WIDTH} -h 90%"), "keys and help", "help"),
        View::Tree
        | View::Plan
        | View::Status
        | View::Today
        | View::Activity
        | View::Projects
        | View::Picture
        | View::EmptySlot
        | View::Setup => return None,
    };
    Some(Popup { size, title, what })
}

/// A popup's title as `display-popup -T` takes it: `title` in moa's cyan, bold, a space
/// each side. It holds nothing an expansion changes, whichever way it is passed.
pub fn popup_title(title: &str) -> String {
    format!("#[fg=#88c0d0 bold] {title} ")
}

/// One panel's registration: its pane (none outside moa's terminal), its view, the folder
/// its selection is in, whether its view is moa's, and whether moa placed it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PanelReg {
    pub pane: Option<PaneId>,
    pub view: View,
    pub here: Option<String>,
    /// The pane carries moa's `@moa_view`, which the view follows (L8).
    pub managed: bool,
    /// moa started this panel (it runs with `MOA_NO_AUTOSTART`): left untagged in `_moa`, it
    /// gets the tags its spawn would have given it (L18).
    pub placed: bool,
    /// A popup (`moa panel … --once`, S8): tmux closes it when its program ends.
    pub once: bool,
}

/// What `ui.panel` says to a tab id that isn't one (`%<digits>`).
const BAD_PANE: &str = "a panel's tab id looks like %5";

/// What `ui.here` says before the connection said which panel it is.
const NOT_A_PANEL: &str = "say which panel this is first (ui.panel)";

/// The key of a connection's panel row: `c<conn>`.
pub(crate) fn key_of(conn: ConnId) -> String {
    format!("c{}", conn.0)
}

/// A tab id as `ui.panel` and `ui.select_view` take it.
pub(crate) fn pane_arg(pane: &str) -> Result<PaneId, OpError> {
    pane.parse().map_err(|_| OpError(BAD_PANE.into()))
}

/// `ui.panel`: registers `conn` as the panel in `pane`. Its view is the one moa tagged the
/// pane with, else `view`, else the view this pane last had, else the picture (L8). A panel
/// another connection held in that pane is dropped. A panel moa placed that was never tagged
/// is tagged now (L18), unless a cockpit operation runs.
pub(crate) fn register(
    state: &mut State,
    conn: ConnId,
    req: ReqId,
    pane: Option<&str>,
    view: Option<View>,
    placed: bool,
    once: bool,
) -> Vec<Effect> {
    let pane = match pane.map(pane_arg).transpose() {
        Ok(p) => p,
        Err(e) => return vec![reply(conn, req, Err(e))],
    };
    let view = view
        .or_else(|| pane.and_then(|p| state.pane_views.get(&p).copied()))
        .unwrap_or(View::Picture);
    if let Some(p) = pane {
        state.panels.retain(|c, r| *c == conn || r.pane != Some(p));
    }
    // The same panel saying again which it is keeps its folder.
    let here = state.panels.remove(&conn).and_then(|r| r.here);
    let mut reg = PanelReg {
        pane,
        view,
        here,
        managed: false,
        placed,
        once,
    };
    // Not while a cockpit operation runs: the next listing heals it then (L17).
    let mut fx: Vec<Effect> = match crate::cockpit::run::idle(state) {
        true => heal(&mut state.tmux, [&reg]).into_iter().collect(),
        false => Vec::new(),
    };
    resolve(&state.tmux.topology, &mut state.pane_views, &mut reg);
    let (view, managed) = (reg.view, reg.managed);
    state.panels.insert(conn, reg);
    fx.extend(publish_panels(state));
    // The terminals view shows what is running now: one listing as it opens.
    if view == View::Terms {
        fx.extend(state.tmux.refresh());
    }
    fx.push(reply(
        conn,
        req,
        Ok(Done {
            text: String::new(),
            data: json!({"key": key_of(conn), "view": view, "managed": managed}),
        }),
    ));
    fx
}

/// `reg`'s view and `managed` from its pane's `@moa_view`, as the topology has it: a tag
/// naming a view wins (L8). An untagged pane keeps the view it has, as its own. The pane
/// remembers the view either way.
fn resolve(topology: &Topology, pane_views: &mut BTreeMap<PaneId, View>, reg: &mut PanelReg) {
    let Some(pane) = reg.pane else {
        reg.managed = false;
        return;
    };
    let tagged = topology.view_of(pane).and_then(|v| v.parse().ok());
    reg.managed = tagged.is_some();
    reg.view = tagged.unwrap_or(reg.view);
    pane_views.insert(pane, reg.view);
}

/// L8: after a listing, each panel's view and `managed` read again from the tags, and
/// `panels` published when one changed: a panel that registered before moa read its tag (a
/// restart, a spawn just answered) is corrected.
pub(crate) fn resolve_panels(state: &mut State) -> Option<Effect> {
    let topology = &state.tmux.topology;
    for reg in state.panels.values_mut() {
        resolve(topology, &mut state.pane_views, reg);
    }
    publish_panels(state)
}

/// L18: the panels moa placed whose tab sits untagged in `_moa` (their spawn's answer was
/// lost, so nothing tagged them) get the tags a spawn gives: their view, its label, and a
/// tab that stays when the panel stops. Sent at once, and recorded as a spawn's are. A panel
/// the user started is never tagged this way.
fn heal<'a>(tmux: &mut TmuxState, regs: impl IntoIterator<Item = &'a PanelReg>) -> Option<Effect> {
    let conn = tmux.conn()?;
    let topology = &tmux.topology;
    let orphans: Vec<(PaneId, View)> = regs
        .into_iter()
        .filter(|r| r.placed)
        .filter_map(|r| Some((r.pane?, r.view)))
        .filter(|(p, _)| {
            topology.view_of(*p).is_none() && topology.session_name_of(*p) == Some(HIDDEN)
        })
        .collect();
    if orphans.is_empty() {
        return None;
    }
    let mut cmds = Vec::new();
    for (pane, view) in orphans {
        cmds.extend(spawn_tags(pane, view));
        tmux.view_sent(pane, view.word());
    }
    Some(Effect::Tmux {
        conn,
        cmds,
        token: Some(TmuxToken::Tags),
    })
}

/// What every listing does for the panels: [`heal`] when `heal` (a listing taken while a
/// cockpit chain may be in flight doesn't: its retag could land after the chain's), then
/// [`resolve_panels`]. An orphan stays untagged, so a later listing heals it.
pub(crate) fn listed(state: &mut State, heal_now: bool) -> Vec<Effect> {
    let healed = heal_now
        .then(|| heal(&mut state.tmux, state.panels.values()))
        .flatten();
    healed.into_iter().chain(resolve_panels(state)).collect()
}

/// Another tmux server: its pane ids name other tabs, so no panel has its tab any more
/// (L8), as the views the old tabs had go.
pub(crate) fn server_changed(state: &mut State) -> Option<Effect> {
    for reg in state.panels.values_mut() {
        reg.pane = None;
        reg.managed = false;
    }
    publish_panels(state)
}

/// `ui.here`: the folder the panel's selection is in. Not published.
pub(crate) fn here(
    state: &mut State,
    conn: ConnId,
    req: ReqId,
    folder: Option<String>,
) -> Vec<Effect> {
    let result = match state.panels.get_mut(&conn) {
        Some(reg) => {
            reg.here = folder;
            Ok(Done {
                text: String::new(),
                data: json!({}),
            })
        }
        None => Err(OpError(NOT_A_PANEL.into())),
    };
    vec![reply(conn, req, result)]
}

/// The connection closed: its panel goes. A popup's program has ended, and tmux closes the
/// popup once it reaps it, which tmux 3.4 and 3.5 built with utempter may not do until a
/// child of its own ends (5b): there tmux is nudged to reap, as for a stopped panel.
pub(crate) fn gone(state: &mut State, conn: ConnId) -> Vec<Effect> {
    let Some(reg) = state.panels.remove(&conn) else {
        return Vec::new();
    };
    let mut fx: Vec<Effect> = publish_panels(state).into_iter().collect();
    if let Link::Up { conn, version, .. } = &state.tmux.link
        && reg.once
        && version::is(version, LOSE_EXITS)
    {
        fx.push(reap_nudge(*conn));
    }
    fx
}

/// The tmux releases whose Linux builds with utempter can lose a child's exit until tmux
/// reaps another.
const LOSE_EXITS: &[&str] = &["3.4", "3.5"];

/// `panels`, when its rows changed.
pub(crate) fn publish_panels(state: &mut State) -> Option<Effect> {
    state
        .publish_changed(Topic::Panels)
        .map(|m| Effect::Publish(Publish::Model(m)))
}

fn reply(conn: ConnId, req: ReqId, result: Result<Done, OpError>) -> Effect {
    Effect::Reply { conn, req, result }
}

#[cfg(test)]
mod popup_tests {
    use super::View;

    /// The views that open in a popup: exactly the picker, help, terminals, the
    /// new-worktree form and the day's plan.
    #[test]
    fn popups_are_the_picker_help_terminals_the_worktree_form_and_the_day() {
        for view in View::ALL {
            let popup = matches!(
                view,
                View::Picker | View::Help | View::Terms | View::Worktree | View::Day
            );
            assert_eq!(view.is_popup(), popup, "{view}");
        }
    }

    /// The day popup is framed, spelled `day`, titled `☀ today`, and opens as the plan's popup.
    #[test]
    fn the_day_popup_has_its_word_title_and_size() {
        assert_eq!(View::Day.word(), "day");
        assert_eq!("day".parse::<View>().ok(), Some(View::Day));
        assert_eq!(View::Day.label(), "☀ today");
        assert!(View::Day.framed());
        let popup = super::popup_of(View::Day).expect("a popup");
        assert_eq!(popup.size, super::DAY_SIZE);
        assert_eq!(popup.title, super::DAY_TITLE);
        assert_eq!(popup.what, "the day's plan");
        assert_eq!(
            (super::DAY_SIZE, super::DAY_TITLE),
            ("-w 70% -h 60%", "☀ today")
        );
    }
}
