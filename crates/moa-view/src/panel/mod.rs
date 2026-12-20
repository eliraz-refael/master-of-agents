//! A panel's state machine: keys, clicks, pastes and replies in, ops out, and the screen to
//! draw. Keys act on the selected item, never on a row index (V8); nothing here runs a
//! program or touches a file.

use std::fmt::Write as _;

use moa_core::UtcMs;
use moa_core::day::DayState;
use moa_core::model::{Project, ProjectId, ProjectStatus, SessionId, TaskStatus};
use moa_core::op::{Answer, Done, Op, TaskSet};
use moa_core::panel::View;

use crate::ctx::Ctx;
use crate::data::{Data, SessionRow};
use crate::editor::{Edited, Editor};
use crate::geometry::{Geometry, Rect, Size, geometry};
use crate::keys::{self, Action, Key};
use crate::line::{Item, Line, Span, Tone, debug_lines};
use crate::list::{ListState, WHEEL};
use crate::text::{self, clean};
use crate::views::console::{Asked, ConsoleUi, ConsoleView, Palette, Window};
use crate::views::plan::{self, Group};
use crate::views::{self, Face, ViewUi, day, picker, picture, today, tree, worktree};

mod ask;
mod console_keys;
mod day_keys;
mod pick_keys;
mod term_keys;
mod tree_keys;
mod worktree_keys;

use ask::Ask;
pub use console_keys::{CONSOLE_MANAGED, ERROR_AGAIN_MS, PAGE, STILL_WAITING};

/// What a panel asks its loop to do.
// One is built per key, click or reply, so boxing the op buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Out {
    /// Send this op to the daemon; its reply comes back through [`Panel::replied`].
    Send(Op),
    Quit,
    /// The picker is done: it picked, or Esc, Ctrl-c or Ctrl-g closed it (S7). Help is done:
    /// `q`, Esc or Ctrl-c closed it (S10). The new-worktree popup is done: moa made the
    /// worktree, or it was closed.
    Close,
    /// Put this text where the user pastes from: tmux's buffer and the clipboard.
    Copy(String),
    /// Open moa's inbox: the console in a tmux popup over the tab you're on (the tree's moa
    /// row, as `Ctrl-a i`).
    Inbox,
    /// Open `view` in a tmux popup over the tab you're on, for `project` when there is one
    /// (the tree's and the projects view's `w`: the new-worktree popup).
    Popup {
        view: View,
        project: Option<ProjectId>,
    },
}

/// A mouse event, in screen cells. A drag is a move with the left button held; a release,
/// the left button let go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mouse {
    Move { x: u16, y: u16 },
    Click { x: u16, y: u16 },
    Drag { x: u16, y: u16 },
    Release { x: u16, y: u16 },
    WheelUp,
    WheelDown,
}

/// What a mouse event did: the ops it sent, and whether the screen changed (V11).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Handled {
    pub out: Vec<Out>,
    pub redraw: bool,
}

/// How a body line is marked. The selection wins over the hover.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Plain,
    Hovered,
    Selected,
}

/// Everything a frame shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Screen {
    pub geometry: Geometry,
    /// The frame's title (a framed view).
    pub title: Option<String>,
    /// The picture's tab names and the one shown.
    pub tabs: Option<(Vec<&'static str>, usize)>,
    /// The picture's `moa` mark at the right of its tabs.
    pub brand: Option<Span>,
    /// The picker's head lines: its query and a rule. The console's head line.
    pub head: Vec<Line>,
    /// The cell the terminal's cursor stands in, when the view types into its head (the
    /// picker's query) or its input line (the console's).
    pub cursor: Option<(u16, u16)>,
    /// The visible lines, each with its mark.
    pub body: Vec<(Line, Mark)>,
    /// The rule above the picture's activity strip, when the strip shows.
    pub rule: Option<Line>,
    /// The picture's activity strip.
    pub strip: Vec<Line>,
    /// The console's input line.
    pub input: Option<Line>,
    /// The console's `/` palette, one line a row.
    pub palette: Vec<Line>,
    /// The console's bar, as many lines as it has rows.
    pub bar: Vec<Line>,
    /// The footer, as one span. Only the editor is fitted to the footer here (its end is
    /// kept, with a cell left for the cursor); drawing clips the rest.
    pub footer: Span,
    /// A visible line moves: tick while it shows (V10).
    pub animate: bool,
    /// The earliest moment a visible text changes.
    pub wake_at: Option<UtcMs>,
}

/// The screen as text, for snapshots: the picture's tabs and brand; the picker's or the
/// console's head; the body's lines as [`debug_lines`] prints them, each after `> ` when
/// selected, `~ ` when hovered and two spaces otherwise; the picture's rule and strip; the
/// console's input and bar; then the footer.
pub fn debug_screen(screen: &Screen) -> String {
    let mut out = String::new();
    if let Some((_, shown)) = &screen.tabs {
        let _ = writeln!(out, "tabs: {}", picture::tabs_text(*shown));
    }
    if let Some(brand) = &screen.brand {
        out.push_str("brand: ");
        out.push_str(&debug_lines(&[Line::new(vec![brand.clone()])]));
    }
    for line in &screen.head {
        out.push_str("head: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    for (line, mark) in &screen.body {
        out.push_str(match mark {
            Mark::Plain => "  ",
            Mark::Hovered => "~ ",
            Mark::Selected => "> ",
        });
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    if let Some(line) = &screen.rule {
        out.push_str("rule: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    for line in &screen.strip {
        out.push_str("strip: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    if let Some(line) = &screen.input {
        out.push_str("input: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    for line in &screen.palette {
        out.push_str("palette: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    for line in &screen.bar {
        out.push_str("bar: ");
        out.push_str(&debug_lines(std::slice::from_ref(line)));
    }
    let bold = if screen.footer.bold { "*" } else { "" };
    let _ = writeln!(
        out,
        "footer: [{}{bold}]{}",
        screen.footer.tone.word(),
        screen.footer.text
    );
    out
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Prompt {
    editor: Editor,
    ask: Ask,
}

/// A line in the footer. A broadcast event's ends at its deadline and is drawn dim; any
/// other (a reply, an error, the connection's) stays in the warning tone until a key.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Message {
    text: String,
    until: Option<UtcMs>,
}

impl Message {
    fn sticky(text: impl Into<String>) -> Message {
        Message {
            text: text.into(),
            until: None,
        }
    }
}

/// A y/N question and the op `y` sends, fixed when it was asked (V8).
#[derive(Clone, PartialEq, Eq, Debug)]
struct Confirm {
    question: String,
    op: Op,
}

/// One panel: its view, what it lists, what is selected and hovered, and the footer's state.
#[derive(Clone, Debug)]
pub struct Panel {
    view: View,
    ui: ViewUi,
    list: ListState,
    /// The lines of the last build; none for the console, whose build is `built`.
    lines: Vec<Line>,
    prompt: Option<Prompt>,
    confirm: Option<Confirm>,
    /// A reply or a note, until the next key; an event's, until its deadline too.
    message: Option<Message>,
    /// The item under the pointer, kept by identity like the selection (V11).
    hover: Option<Item>,
    /// Where the pointer was last seen.
    pointer: Option<(u16, u16)>,
    /// moa gave this panel its view (its `panels` row says `managed`, L8).
    managed: bool,
    /// It draws in a tmux popup (`--once`, S8), which tmux frames: it draws no frame of its
    /// own (S11).
    popup: bool,
    /// Its `panels` row names a tab: moa can place it there.
    in_tab: bool,
    /// The sheet's open its row last said (S9): a new number opens it afresh, and `None` in
    /// a sheet moa placed is a closed one, which draws nothing.
    open: Option<i64>,
    /// The title of the pick the picker sent and waits on: its `Ok` closes the picker.
    /// Another Enter waits for it.
    picking: Option<String>,
    /// The tag of that pick's send, or of the new-worktree popup's request: only its reply
    /// closes the view. Other ops the view sends (the terminals view's name, note, timeout and
    /// close) have replies of their own.
    pick_tag: Option<u64>,
    /// The picker's matches, kept while the data's revision and the query stay.
    picks: Option<Picks>,
    /// What the console keeps: its paged-in rows, cards, errors, input, scroll and waits.
    console: ConsoleUi,
    /// The console's last build, its bar cut to the rows it has; `lines` stays empty.
    built: ConsoleView,
    /// What the console's feed showed of it.
    window: Window,
    /// The console's `/` palette for the last build's draft, if open.
    palette: Option<Palette>,
    /// The loop's connection isn't up: the console's head line says so.
    link_down: bool,
}

/// The picker's matches for one revision of the data and one query.
#[derive(Clone, Debug)]
struct Picks {
    revision: u64,
    query: String,
    matched: picker::Matched,
}

/// The picker's matches for `data` and `query`: those in `cache` while they still hold.
fn picks<'c>(cache: &'c mut Option<Picks>, data: &Data, query: &str) -> &'c picker::Matched {
    let stale = cache
        .as_ref()
        .is_none_or(|p| p.revision != data.revision() || p.query != query);
    if stale {
        *cache = Some(Picks {
            revision: data.revision(),
            query: query.to_string(),
            matched: picker::matched(data, query),
        });
    }
    &cache.as_ref().expect("just filled").matched
}

const CANCELLED: &str = "cancelled";
/// What Ctrl-c, or `q` in the picture, says in a panel moa manages (L14).
const MANAGED: &str = "this panel is part of moa's layout; Ctrl-a r repairs the layout";
/// How every y/N question ends.
const QUESTION_END: &str = "? y/N";
/// The managed line for a footer too narrow for [`MANAGED`] (31 columns).
const MANAGED_SHORT: &str = "moa's layout · Ctrl-a r repairs";

/// What `y` on a choice card says in the today view (coach 3): its choices are the console's.
pub const CHOICES_IN_CONSOLE: &str = "this card has choices: answer it in the console";

/// How long a broadcast event stays in the footer, in milliseconds.
pub const EVENT_SHOWN_MS: i64 = 8_000;

/// The body width a view is built for: at least 10 cells (V2).
fn build_width(g: &Geometry) -> u16 {
    g.body.w.max(10)
}

impl Panel {
    pub fn new(view: View) -> Panel {
        Panel {
            view,
            ui: ViewUi::default(),
            list: ListState::default(),
            lines: Vec::new(),
            prompt: None,
            confirm: None,
            message: None,
            hover: None,
            pointer: None,
            managed: false,
            popup: false,
            in_tab: false,
            open: None,
            picking: None,
            pick_tag: None,
            picks: None,
            console: ConsoleUi::default(),
            built: ConsoleView::default(),
            window: Window::default(),
            palette: None,
            link_down: false,
        }
    }

    /// The view's own state, for a test to set (the big picture's opened groups, say).
    #[cfg(feature = "fixture")]
    pub fn ui_mut(&mut self) -> &mut ViewUi {
        &mut self.ui
    }

    pub fn view(&self) -> View {
        self.view
    }

    /// Whether moa gave this panel its view, as its row last said (L8).
    pub fn managed(&self) -> bool {
        self.managed
    }

    /// Shows another view, from its top, with nothing asked or said and nothing the console
    /// kept. Whether moa manages the panel, whether it is a popup, and what its row last said
    /// of its tab, its sheet's open and its window's spot stay as they are.
    pub fn set_view(&mut self, view: View) {
        if view != self.view {
            let (managed, popup, in_tab, open) = (self.managed, self.popup, self.in_tab, self.open);
            let spot = self.ui.spot;
            *self = Panel::new(view);
            self.managed = managed;
            self.popup = popup;
            self.in_tab = in_tab;
            self.open = open;
            self.ui.spot = spot;
        }
    }

    /// The session in the agent spot of the panel's window, as its own row last said.
    pub fn spot(&self) -> Option<SessionId> {
        self.ui.spot
    }

    /// Follows the panel's own `panels` row (`key`, from `ui.panel`'s reply): the view moa
    /// gives it, and whether moa manages it (L8); for a sheet, its open (S9), a new one of
    /// which starts it afresh; the session in its window's agent spot, which the tree marks.
    /// A row for another key, or none, changes nothing. True when the view changed.
    pub fn follow(&mut self, data: &Data, key: &str) -> bool {
        let Some(row) = data.panels.get(key) else {
            return false;
        };
        self.managed = row.managed;
        self.in_tab = row.pane.is_some();
        let changed = row.view != self.view;
        self.set_view(row.view);
        if row.sheet.is_some() && row.sheet != self.open {
            self.reset_pick();
        }
        self.open = row.sheet;
        let was = self.ui.spot;
        self.ui.spot = row.spot;
        // A cursor on the old spot's row follows the spot to its new one. The tree's Enter
        // focuses the agent in the same chain that swaps it in: the tree loses focus (and
        // its cursor goes back to the old spot) before the new spot's row arrives.
        if row.spot != was
            && self.shown() == View::Tree
            && !self.typing()
            && let Some(old) = tree::marked(data, was)
            && self.selected() == Some(&old)
            && let Some(new) = tree::marked(data, row.spot)
        {
            self.select(&new);
        }
        changed
    }

    /// A sheet moa placed in a tab whose row says it is closed (S9): it waits, parked, for
    /// its next open, and draws nothing meanwhile. One you started, or a popup, always
    /// draws.
    fn closed(&self) -> bool {
        self.view.is_sheet() && self.managed && self.in_tab && !self.popup && self.open.is_none()
    }

    /// Marks the panel as moa's before any row says so: moa tags a panel it places as it
    /// starts it (L7). The panel's row, once it comes, decides from then on.
    pub fn set_managed(&mut self, managed: bool) {
        self.managed = managed;
    }

    /// Whether the loop's connection is up, as the console's head line says.
    pub fn set_link_up(&mut self, up: bool) {
        self.link_down = !up;
    }

    /// Marks the panel as drawn in a tmux popup (S8), which tmux frames, so it draws no frame
    /// of its own (S11).
    pub fn set_popup(&mut self, popup: bool) {
        self.popup = popup;
    }

    /// Ctrl-c (L14): it cancels an open prompt or y/N; with nothing open it quits as `q`
    /// does in the picture (see [`quit`](Panel::quit)). The picker and help close, as Esc
    /// closes the picker, and never say the managed line (S7, S9); so does any view drawn in
    /// a popup (moa's inbox).
    pub fn interrupt(&mut self) -> Option<Out> {
        self.hover = None;
        if self.prompt.take().is_some() || self.confirm.take().is_some() {
            self.say(CANCELLED);
            return None;
        }
        if self.view.is_popup() || self.popup {
            return Some(Out::Close);
        }
        self.quit()
    }

    /// The picker, or help, opens again (S9): the query empty, the first row selected and
    /// help at its top, nothing said.
    pub fn reset_pick(&mut self) {
        self.ui.query.clear();
        self.list = ListState::default();
        self.hover = None;
        self.message = None;
        self.forget_pick();
    }

    /// The pick's reply is in, or won't come: another Enter may pick, or ask for a worktree.
    fn forget_pick(&mut self) {
        self.picking = None;
        self.pick_tag = None;
        self.ui.worktree.busy = false;
        self.ui.day.busy = false;
    }

    /// A pick, or the new-worktree or day popup's request, waits for its reply.
    fn waiting(&self) -> bool {
        self.picking.is_some() || self.ui.worktree.busy || self.ui.day.busy
    }

    /// The connection ended, or an op couldn't be sent: no reply the panel waits on will
    /// come. Another Enter may pick, the console may ask for a page again, and its draft
    /// stays as it is.
    pub fn forget_replies(&mut self) {
        self.forget_pick();
        self.ui.worktree.asked = None;
        self.ui.worktree.latest_question = None;
        // A new connection counts its tags from 1 again: one kept here would take the reply
        // to another op sent under the same tag.
        self.ui.worktree.pending_questions.clear();
        self.console.asked = None;
        self.console.waits.clear();
    }

    /// An op the panel asked to send went out under `tag`. The first one after a pick (or
    /// the new-worktree popup's request) is the pick's: its reply is the one that closes the
    /// view. One the console asked for is waited on by its tag.
    pub fn sent(&mut self, tag: u64) {
        if self.waiting() && self.pick_tag.is_none() {
            self.pick_tag = Some(tag);
        }
        if let Some(asked) = self.console.asked.take() {
            self.console.waits.insert(tag, asked);
        }
    }

    /// Quits a panel you started, and leaves one moa manages where it is, saying why
    /// (L14): a managed panel that quit would leave a hole in moa's layout.
    fn quit(&mut self) -> Option<Out> {
        if self.managed {
            self.say(MANAGED);
            None
        } else {
            Some(Out::Quit)
        }
    }

    /// The frame's title: the view's label; the console's names the brain (B9); the plan
    /// panel's day face has the day's.
    fn title(&self, data: &Data, ctx: &Ctx) -> String {
        let label = self.view.label();
        match &data.brain {
            Some(brain) if self.view == View::Console => {
                format!("{label} · {}", clean(&brain.name))
            }
            _ if self.shown() == View::Today && self.view != View::Picture => {
                today::title(data, ctx)
            }
            _ if self.face() == Some(View::Plan) => View::Plan.label().to_string(),
            _ => label.to_string(),
        }
    }

    /// The view the picture's shown tab draws; `None` for every other view.
    fn tab(&self) -> Option<View> {
        (self.view == View::Picture).then(|| picture::tab_view(&self.ui))
    }

    /// The view a `plan` or `today` panel's face draws: the day (the today view) or the big
    /// picture; `None` for every other view.
    fn face(&self) -> Option<View> {
        matches!(self.view, View::Plan | View::Today).then(|| match self.ui.face {
            Face::Day => View::Today,
            Face::Big => View::Plan,
        })
    }

    /// The view whose lines the body shows: the picture's tab, else the plan panel's face,
    /// else the panel's own.
    fn shown(&self) -> View {
        self.tab().or(self.face()).unwrap_or(self.view)
    }

    /// The selected line's item.
    pub fn selected(&self) -> Option<&Item> {
        self.list.selected(&self.lines)
    }

    /// Selects the line standing for `item`, if the last build listed it.
    pub fn select(&mut self, item: &Item) -> bool {
        let at = self
            .lines
            .iter()
            .position(|l| l.selectable() && l.item.as_ref() == Some(item));
        if at.is_some() {
            self.list.sel = at;
            self.list.tracking = true;
        }
        at.is_some()
    }

    /// Rebuilds the lines from `data`, keeps the selection on its item (V8) and the view on
    /// the selection, and drops a hover whose item left the list.
    fn refresh(&mut self, data: &Data, ctx: &Ctx, size: Size) -> Geometry {
        if self.view == View::Worktree {
            self.start_form(data);
        }
        if self.view == View::Day {
            day::sync(&mut self.ui.day, data, ctx.today);
        }
        let mut g = geometry(self.view, self.view.framed() && !self.popup, size);
        if self.view == View::Worktree {
            // The account line takes a row from the body; a head with no room for it leaves
            // the line out, and the name line and the cursor stay.
            let choices = self.ui.worktree.choices(data).is_some();
            let taller = g.with_form_rows(1);
            let room = taller.head != g.head;
            self.ui.worktree.account_row = choices && room;
            if choices && room {
                g = taller;
            }
        }
        let was = self.selected().cloned();
        let width = build_width(&g);
        self.lines = if self.view == View::Picker {
            let m = picks(&mut self.picks, data, &self.ui.query);
            picker::lines(m, &self.ui.query, ctx, width)
        } else if self.view == View::Console {
            g = self.console_refresh(data, ctx, g);
            Vec::new()
        } else {
            views::build(self.face().unwrap_or(self.view), data, ctx, &self.ui, width)
        };
        self.list.reselect(was.as_ref(), &self.lines);
        self.list.follow(&self.lines, usize::from(g.body.h));
        if let Some(hover) = &self.hover {
            let listed = self
                .lines
                .iter()
                .any(|l| l.selectable() && l.item.as_ref() == Some(hover));
            if !listed {
                self.hover = None;
            }
        }
        g
    }

    /// A key press. It clears the hover, the console's marking and the last message; Ctrl-c is
    /// [`interrupt`](Panel::interrupt) from anywhere, and a prompt or a question takes any
    /// other key first.
    pub fn key(&mut self, k: Key, data: &Data, ctx: &Ctx, size: Size) -> Vec<Out> {
        let g = self.refresh(data, ctx, size);
        self.hover = None;
        self.message = None;
        self.console_unmark();
        if k == Key::Ctrl('c') {
            return self.interrupt().into_iter().collect();
        }
        if let Some(confirm) = self.confirm.take() {
            return if k == Key::Char('y') {
                vec![Out::Send(confirm.op)]
            } else {
                Vec::new()
            };
        }
        if let Some(mut prompt) = self.prompt.take() {
            return match prompt.editor.key(k) {
                Edited::Typing => {
                    self.prompt = Some(prompt);
                    Vec::new()
                }
                Edited::Cancelled => self.say(CANCELLED),
                Edited::Done(text) => self.answered(prompt.ask, text, data, ctx),
            };
        }
        let body = usize::from(g.body.h);
        if self.view == View::Picker {
            return self.pick_key(k, data, body);
        }
        if self.view == View::Worktree {
            return self.form_key(k, data, ctx, body);
        }
        if self.view == View::Day {
            return self.day_key(k, data, ctx);
        }
        if self.view == View::Console {
            return self.console_key(k, data, ctx, body);
        }
        let (tab, face) = (self.ui.tab, self.ui.face);
        let mut out = Vec::new();
        // The picture's rows follow its tab's keys (V21), the plan panel's its face's.
        for action in keys::actions(self.view, self.tab().or(self.face()), k) {
            if let Some(done) = self.act(*action, data, ctx, body) {
                out = done;
                break;
            }
        }
        if self.ui.tab != tab || self.ui.face != face {
            // The new tab's or face's lines, so its first item is selected now.
            self.refresh(data, ctx, size);
        }
        out
    }

    /// A mouse event (V11): a move or a drag marks the row under the pointer, a click selects
    /// it and acts as Enter, the wheel scrolls three lines; a release does nothing. In the
    /// console, a click on a button presses it; a drag from a press off the buttons marks
    /// the feed's rows and the release copies them; a click, a key or the wheel unmarks.
    pub fn mouse(&mut self, m: Mouse, data: &Data, ctx: &Ctx, size: Size) -> Handled {
        let g = self.refresh(data, ctx, size);
        let was = self.hover.clone();
        let mut out = Vec::new();
        // A click takes the console's marking away before anything else.
        let unmarked = matches!(m, Mouse::Click { .. }) && self.console_unmark();
        match m {
            Mouse::Move { x, y } | Mouse::Drag { x, y } => {
                self.pointer = Some((x, y));
                self.hover = self.item_at(g.body, x, y);
                if matches!(m, Mouse::Drag { .. }) && self.console_drag(g.body, y) {
                    return Handled { out, redraw: true };
                }
            }
            Mouse::Click { x, y } => {
                self.pointer = Some((x, y));
                if let Some(command) = self.button_at(&g, x, y) {
                    // Like any other click: a question is answered no, a prompt ignores it.
                    if self.confirm.take().is_some() {
                        return Handled { out, redraw: true };
                    }
                    if self.prompt.is_some() {
                        return Handled {
                            out,
                            redraw: unmarked,
                        };
                    }
                    // A click on a button presses it.
                    self.message = None;
                    let out = self.press(command, data, ctx.now);
                    return Handled { out, redraw: true };
                }
                // Off the buttons, a press on the console's feed may start a drag.
                self.console_press(g.body, x, y);
                let hit = self.row_at(g.body, x, y);
                self.hover = hit.and_then(|i| self.lines[i].item.clone());
                if let Some(i) = hit {
                    if self.confirm.take().is_some() {
                        // A click answers a question no.
                        return Handled { out, redraw: true };
                    }
                    if self.prompt.is_none() {
                        self.list.sel = Some(i);
                        self.list.tracking = true;
                        self.message = None;
                        out = self
                            .act(Action::Activate, data, ctx, usize::from(g.body.h))
                            .unwrap_or_default();
                        return Handled { out, redraw: true };
                    }
                }
            }
            Mouse::Release { y, .. } if self.view == View::Console => {
                let (out, redraw) = self.console_release(g.body, y);
                return Handled { out, redraw };
            }
            Mouse::Release { .. } => {}
            Mouse::WheelUp | Mouse::WheelDown if self.view == View::Console => {
                self.console_unmark();
                let by = isize::try_from(WHEEL).unwrap_or(isize::MAX);
                let by = if m == Mouse::WheelDown { by } else { -by };
                self.console_scroll(usize::from(g.body.h), by);
                return Handled { out, redraw: true };
            }
            Mouse::WheelUp | Mouse::WheelDown => {
                let down = m == Mouse::WheelDown;
                self.list.wheel(&self.lines, usize::from(g.body.h), down);
                self.hover = self.pointer.and_then(|(x, y)| self.item_at(g.body, x, y));
                return Handled { out, redraw: true };
            }
        }
        Handled {
            out,
            redraw: unmarked || was != self.hover,
        }
    }

    /// The selectable line drawn at screen cell (`x`, `y`), if any.
    fn row_at(&self, body: Rect, x: u16, y: u16) -> Option<usize> {
        if !body.contains(x, y) {
            return None;
        }
        self.list
            .row_at(&self.lines, usize::from(y - body.y), usize::from(body.h))
    }

    fn item_at(&self, body: Rect, x: u16, y: u16) -> Option<Item> {
        self.row_at(body, x, y)
            .and_then(|i| self.lines[i].item.clone())
    }

    /// Focus left the panel: the hover mark goes, and the tree's cursor goes back to the row
    /// marking the session in the spot ([`tree::marked`]), unless a prompt or a y/N question
    /// is open under it; the view follows it there, even when the cursor was already on it
    /// (the wheel may have scrolled it away). With no spot the cursor stays. True when
    /// either changed.
    pub fn blur(&mut self, data: &Data) -> bool {
        let hovered = self.hover.take().is_some();
        let back = self.shown() == View::Tree && !self.typing();
        let moved = back
            && tree::marked(data, self.ui.spot).is_some_and(|item| {
                let stays = self.selected() == Some(&item) && self.list.tracking;
                self.select(&item) && !stays
            });
        hovered || moved
    }

    /// Whether a prompt is being answered: the footer is its editor, and the terminal's
    /// cursor stands after it.
    pub fn prompting(&self) -> bool {
        self.prompt.is_some()
    }

    /// Whether the next key is typed into the footer: a prompt's editor or a y/N question.
    pub fn typing(&self) -> bool {
        self.prompt.is_some() || self.confirm.is_some()
    }

    /// Whether `k` quits this panel when nothing is being typed: Ctrl-c, `q` in the picture,
    /// and the picker's and the new-worktree popup's closing keys ([`pick_keys::closes`]), in
    /// a panel moa doesn't manage (L14).
    pub fn quits(&self, k: Key) -> bool {
        if self.managed {
            false
        } else if matches!(self.view, View::Picker | View::Worktree | View::Day) {
            pick_keys::closes(k)
        } else {
            keys::actions(self.view, self.tab().or(self.face()), k).contains(&Action::Quit)
        }
    }

    /// Pasted text goes to the prompt being answered, else into the picker's query, the
    /// new-worktree popup's line being edited or the console's input.
    pub fn paste(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            prompt.editor.paste(text);
        } else if self.view == View::Picker {
            self.edit_query(|e| e.paste(text));
        } else if self.view == View::Worktree {
            self.form_paste(text);
        } else if self.view == View::Console {
            self.console.draft.paste(text);
            self.reopen_if_edited();
        }
    }

    /// An op's reply: the footer shows its text's last non-empty line, or nothing. The
    /// pick that went through closes the view ([`Out::Close`]); one refused stays in its
    /// footer, the view still open (S7). Only the reply to the pick's own send (`tag`, see
    /// [`Panel::sent`]) counts: another op's reply neither closes nor frees the pick. In
    /// moa's inbox, a `/focus` that went (a strip's, a feed's or one typed) closes it; one
    /// refused stays in its footer. The new-worktree popup's request is answered in its form
    /// ([`Panel::form_replied`]).
    pub fn replied(&mut self, tag: u64, result: Result<Done, String>) -> Option<Out> {
        if let Some(asked) = self.console.waits.remove(&tag) {
            let jumped = self.popup
                && result.is_ok()
                && matches!(&asked, Asked::Command { line, .. } if console_keys::focuses(line));
            self.console_replied(asked, result);
            return jumped.then_some(Out::Close);
        }
        if self.awaits_accounts(tag) {
            self.ui.worktree.pending_questions.remove(&tag);
            self.accounts_replied(tag, result);
            return None;
        }
        if self.ui.worktree.busy && self.pick_tag == Some(tag) {
            self.forget_pick();
            return self.form_replied(result);
        }
        if self.ui.day.busy && self.pick_tag == Some(tag) {
            self.forget_pick();
            return self.day_replied(result);
        }
        let ok = self.show(result);
        if self.picking.is_some() && self.pick_tag == Some(tag) {
            self.forget_pick();
            return ok.then_some(Out::Close);
        }
        None
    }

    /// The footer shows a result's last non-empty line, or nothing, and says whether it was
    /// an `Ok`. It answers no pick, so it never closes the view.
    pub fn show(&mut self, result: Result<Done, String>) -> bool {
        let ok = result.is_ok();
        let text = match result {
            Ok(done) => done.text,
            Err(e) => e,
        };
        self.message = text
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(Message::sticky);
        ok
    }

    /// A line for the footer from the panel's loop (the connection, say, or an error event),
    /// until the next key.
    pub fn note(&mut self, text: &str) {
        self.message = Some(Message::sticky(text));
    }

    /// An error the daemon told of at `now`: the footer's, as [`note`](Panel::note); the
    /// console also shows it in its feed, the same text at most once in
    /// [`ERROR_AGAIN_MS`] (B10).
    pub fn error(&mut self, text: &str, now: UtcMs) {
        self.note(text);
        if self.view == View::Console {
            self.console_error(text, now);
        }
    }

    /// A broadcast event that came at `now`: the footer shows it, dim, for
    /// [`EVENT_SHOWN_MS`] or until a key. It never hides a line that stays until a key.
    pub fn event(&mut self, text: &str, now: UtcMs) {
        if self.message.as_ref().is_some_and(|m| m.until.is_none()) {
            return;
        }
        self.message = Some(Message {
            text: text.to_string(),
            until: Some(UtcMs(now.0.saturating_add(EVENT_SHOWN_MS))),
        });
    }

    /// The message the footer may show at `now`: none once an event's deadline has passed.
    fn message_at(&self, now: UtcMs) -> Option<&Message> {
        self.message
            .as_ref()
            .filter(|m| m.until.is_none_or(|t| now < t))
    }

    /// The frame to draw now. A closed sheet's is blank, with nothing to move or change.
    pub fn screen(&mut self, data: &Data, ctx: &Ctx, size: Size) -> Screen {
        if self.closed() {
            return Screen {
                geometry: geometry(self.view, false, size),
                title: None,
                tabs: None,
                brand: None,
                head: Vec::new(),
                cursor: None,
                body: Vec::new(),
                rule: None,
                strip: Vec::new(),
                input: None,
                palette: Vec::new(),
                bar: Vec::new(),
                footer: Span::new("", Tone::Dim),
                animate: false,
                wake_at: None,
            };
        }
        let g = self.refresh(data, ctx, size);
        let shown = self
            .lines
            .iter()
            .enumerate()
            .skip(self.list.top)
            .take(usize::from(g.body.h));
        let mut body: Vec<(Line, Mark)> = shown.map(|(i, l)| (l.clone(), self.mark(i))).collect();
        let mut tabs = None;
        let mut brand = None;
        let mut head = Vec::new();
        let mut cursor = None;
        let mut input = None;
        let mut bar = Vec::new();
        let mut palette = Vec::new();
        if self.view == View::Console {
            let parts = self.console_parts(data, ctx, &g);
            (head, body, cursor, input, palette, bar) = (
                parts.head,
                parts.body,
                parts.cursor,
                parts.input,
                parts.palette,
                parts.bar,
            );
        } else if let Some(r) = g.head.filter(|r| r.h > 0 && r.w > 0) {
            let (built, row) = if self.view == View::Worktree {
                let built = worktree::head(data, ctx, &self.ui, build_width(&g));
                (built, worktree::cursor_row(&self.ui.worktree))
            } else {
                let m = picks(&mut self.picks, data, &self.ui.query);
                (picker::head(m, &self.ui.query, build_width(&g)), Some(0))
            };
            head = built.lines.into_iter().take(usize::from(r.h)).collect();
            if let Some(row) = row.filter(|row| *row < r.h) {
                let x = u16::try_from(built.cursor).unwrap_or(u16::MAX).min(r.w - 1);
                cursor = Some((r.x + x, r.y + row));
            }
        }
        let mut rule = None;
        let mut strip = Vec::new();
        if self.view == View::Picture {
            let tab = self.ui.tab % picture::TABS.len();
            tabs = Some((picture::tab_names(), tab));
            // Only the strip's drawn rows make the brand spin: none when it is left out.
            let strip_rows = g.strip.map_or(0, |r| r.h);
            let line = picture::brand(data, ctx, strip_rows);
            // A tab row with no cells shows no brand, so nothing spins for it.
            let row = g.tabs.filter(|r| r.h > 0).map_or(0, |r| r.w);
            brand = picture::brand_fits(tab, &line, row).then_some(line);
            if let Some(r) = g.strip {
                rule = Some(picture::rule(r.w));
                strip = picture::strip(data, ctx, r.w, r.h);
            }
        }
        // Only what is on screen moves or changes (V10).
        let visible = || {
            body.iter()
                .map(|(l, _)| l)
                .chain(&strip)
                .chain(&brand)
                .chain(&head)
        };
        let animate = visible().any(|l| l.animated);
        // An event in the footer goes at its deadline.
        let footer_ends = if self.typing() {
            None
        } else {
            self.message_at(ctx.now).and_then(|m| m.until)
        };
        // A deadline already past would wake the panel again at once, forever.
        let wake_at = visible()
            .filter_map(|l| l.changes_at)
            .chain(footer_ends)
            .filter(|t| *t > ctx.now)
            .min();
        Screen {
            title: g.framed.then(|| self.title(data, ctx)),
            tabs,
            brand: brand.and_then(|l| l.spans.into_iter().next()),
            head,
            cursor,
            body,
            rule,
            strip,
            input,
            palette,
            bar,
            footer: self.footer(data, ctx, g.footer.w),
            animate,
            wake_at,
            geometry: g,
        }
    }

    /// Line `i`'s mark; a wrapped line takes its item's.
    fn mark(&self, i: usize) -> Mark {
        let mut owner = i;
        while owner > 0 && self.lines[owner].more {
            owner -= 1;
        }
        let line = &self.lines[owner];
        if !line.selectable() {
            Mark::Plain
        } else if self.list.sel == Some(owner) {
            Mark::Selected
        } else if line.item.is_some() && line.item == self.hover {
            Mark::Hovered
        } else {
            Mark::Plain
        }
    }

    /// The footer: the prompt, else the question, else the message, else the count of rows
    /// that couldn't be read (V18), else the key hints.
    fn footer(&self, data: &Data, ctx: &Ctx, width: u16) -> Span {
        let now = ctx.now;
        if let Some(prompt) = &self.prompt {
            let shown = prompt.editor.shown(usize::from(width).saturating_sub(1));
            return Span::bold(shown, Tone::Text);
        }
        if let Some(confirm) = &self.confirm {
            return Span::new(
                fit_question(&clean(&confirm.question), usize::from(width)),
                Tone::Warn,
            );
        }
        if let Some(message) = self.message_at(now) {
            let tone = if message.until.is_some() {
                Tone::Dim
            } else {
                Tone::Warn
            };
            let text = if message.text == MANAGED && text::width(MANAGED) > usize::from(width) {
                MANAGED_SHORT.to_string()
            } else {
                clean(&message.text)
            };
            return Span::new(text::ellipsize(&text, usize::from(width)), tone);
        }
        let unreadable = data.unreadable();
        if unreadable > 0 {
            return Span::new(
                text::ellipsize(
                    &format!("{unreadable} rows from moa couldn't be shown"),
                    usize::from(width),
                ),
                Tone::Warn,
            );
        }
        if self.view == View::Worktree {
            return Span::new(
                worktree::hint(&self.ui.worktree, data, usize::from(width)),
                Tone::Dim,
            );
        }
        if self.view == View::Day {
            return Span::new(day::hint(&self.ui.day, data, ctx.today), Tone::Dim);
        }
        let adopted = self.selected_session(data).is_some_and(|row| row.adopted);
        // The picture's hints are its shown tab's (V21).
        let hint = match self.tab() {
            Some(tab) => keys::picture_hint(tab, adopted),
            None => keys::hint(self.shown(), adopted),
        };
        Span::new(hint, Tone::Dim)
    }

    /// The folder the selected row is in: a session's, a project's, a task's session's, a
    /// terminal's.
    pub fn here(&self, data: &Data) -> Option<String> {
        match self.selected()? {
            Item::Session(id) => data.sessions.get(id)?.session.cwd.clone(),
            Item::Project(id) => data.projects.get(id)?.path.clone(),
            Item::Task(id) => {
                let session = data.tasks.get(id)?.session_id?;
                data.sessions.get(&session)?.session.cwd.clone()
            }
            Item::Term { pane } => {
                Some(data.terms.get(pane)?.folder.clone()).filter(|f| !f.is_empty())
            }
            Item::Conversation(id) => Some(data.conversations.get(id)?.folder.clone()),
            Item::Repo(folder) => Some(folder.clone()),
            Item::Group(_) | Item::NoProject | Item::Suggestion(_) | Item::Moa | Item::Day => None,
        }
    }

    fn selected_session<'d>(&self, data: &'d Data) -> Option<&'d SessionRow> {
        match self.selected()? {
            Item::Session(id) => data.sessions.get(id),
            _ => None,
        }
    }

    /// The project of the selected row, for `n` and `N` (V21) and `w`: `None` when the row
    /// can't have one (a group, a suggestion), `Some(None)` when it has none.
    fn selected_project<'d>(&self, data: &'d Data) -> Option<Option<&'d Project>> {
        let id = match self.selected()? {
            Item::Session(id) => data.sessions.get(id)?.session.project_id,
            Item::Task(id) => data.tasks.get(id)?.project_id,
            Item::Project(id) => Some(*id),
            Item::NoProject => None,
            Item::Group(_)
            | Item::Suggestion(_)
            | Item::Term { .. }
            | Item::Moa
            | Item::Conversation(_)
            | Item::Repo(_)
            | Item::Day => return None,
        };
        Some(id.and_then(|id| data.projects.get(&id)))
    }

    fn say(&mut self, text: &str) -> Vec<Out> {
        self.message = Some(Message::sticky(text));
        Vec::new()
    }

    fn ask(&mut self, label: String, prefill: String, ask: Ask) -> Vec<Out> {
        self.prompt = Some(Prompt {
            editor: Editor::new(label, prefill),
            ask,
        });
        Vec::new()
    }

    /// `s` in the big picture: asks to pause the group's project.
    fn shelve(&mut self, group: Group, data: &Data) -> Vec<Out> {
        let project = match group {
            Group::Project(id) => data.projects.get(&id),
            Group::None => None,
        };
        let Some(project) = project else {
            return self.say("no project to shelve");
        };
        // A paused project is listed only for a session of it waiting on you.
        if project.status == ProjectStatus::Paused {
            return self.say(&format!("{} is already shelved", clean(&project.name)));
        }
        let name = project.name.clone();
        let question = format!("shelve {name}? y/N");
        let op = Op::ProjectSet {
            name,
            status: Some("paused".into()),
            look: None,
            hint: None,
        };
        self.confirm(question, op)
    }

    fn confirm(&mut self, question: String, op: Op) -> Vec<Out> {
        self.confirm = Some(Confirm { question, op });
        Vec::new()
    }

    /// Does `action` to the selected item. `None` when it doesn't apply to it, so the key's
    /// next meaning is tried.
    fn act(&mut self, action: Action, data: &Data, ctx: &Ctx, body: usize) -> Option<Vec<Out>> {
        let selected = self.selected().cloned();
        let session = self.selected_session(data);
        match action {
            Action::Down | Action::Up => self.list.step(&self.lines, action == Action::Down),
            Action::Top | Action::Bottom => self.list.ends(&self.lines, action == Action::Bottom),
            Action::PageUp | Action::PageDown => {
                self.list
                    .page(&self.lines, body, action == Action::PageDown);
            }
            // Help's and the terminals view's `q` and Esc close them, as Ctrl-c does (S10).
            Action::Quit if self.view.is_popup() && self.view != View::Picker => {
                return Some(vec![Out::Close]);
            }
            Action::Quit => return Some(self.quit().into_iter().collect()),
            // A click on a row of the new-worktree popup's search picks it.
            Action::Activate if self.view == View::Worktree => {
                return Some(match self.ui.worktree.searching {
                    true => self.form_pick(data, ctx),
                    false => Vec::new(),
                });
            }
            Action::Activate
                if self.view.is_popup() && !matches!(self.view, View::Help | View::Day) =>
            {
                return Some(self.pick(data));
            }
            // A big picture's group row opens or closes the group; the selection stays on it.
            Action::Activate
                if self.shown() == View::Plan
                    && matches!(selected, Some(Item::Project(_) | Item::NoProject)) =>
            {
                let group = plan::group_of(selected.as_ref()?, data)?;
                if !self.ui.plan_open.remove(&group) {
                    self.ui.plan_open.insert(group);
                }
            }
            Action::Activate => {
                return match selected? {
                    Item::Session(id) => {
                        Some(vec![Out::Send(Op::SessionFocus { q: id.to_string() })])
                    }
                    Item::Group(path) => {
                        let folded = data
                            .brain
                            .as_ref()
                            .is_some_and(|b| b.folded.contains(&path));
                        Some(vec![Out::Send(Op::GroupFold {
                            path,
                            collapsed: !folded,
                        })])
                    }
                    // The day face goes to the task's session, else its project's.
                    Item::Task(id) if self.shown() == View::Today => {
                        let task = data.tasks.get(&id)?;
                        match today::session_for(data, task) {
                            Some(s) => Some(vec![Out::Send(Op::SessionFocus { q: s.to_string() })]),
                            None => Some(self.say(&today::no_session(data, task))),
                        }
                    }
                    Item::Task(id) => match data.tasks.get(&id)?.session_id {
                        Some(s) => Some(vec![Out::Send(Op::SessionFocus { q: s.to_string() })]),
                        None => Some(self.say("no session linked to this task")),
                    },
                    // The state line asks moa for a plan, or opens the day's popup.
                    Item::Day => Some(match day::state_of(data, ctx.today) {
                        DayState::NoDraft => vec![Out::Send(Op::ConsoleCommand {
                            line: "/plan".to_string(),
                        })],
                        DayState::Drafting => Vec::new(),
                        _ => vec![day_popup()],
                    }),
                    // Opens or closes the project's rows; the selection stays on it (V8).
                    Item::Project(id) => {
                        if !self.ui.expanded.remove(&id) {
                            self.ui.expanded.insert(id);
                        }
                        Some(Vec::new())
                    }
                    Item::Moa => Some(vec![Out::Inbox]),
                    // Brought back by its id, as the picker's pick does.
                    Item::Conversation(id) => Some(vec![Out::Send(Op::SessionFocus { q: id })]),
                    Item::NoProject | Item::Suggestion(_) | Item::Term { .. } | Item::Repo(_) => {
                        None
                    }
                };
            }
            Action::Close | Action::Rename | Action::Note | Action::Timeout
                if self.view == View::Terms =>
            {
                return self.term_key(action, data);
            }
            Action::NewSession if self.shown() == View::Tree => {
                return self.tree_key(action, data, ctx);
            }
            Action::NewSession | Action::ChooseAccount => {
                let project = self.selected_project(data)?;
                let choose = action == Action::ChooseAccount;
                return Some(self.open_in_project(project, choose, data, ctx));
            }
            // The popup for the row's project, as `n` finds it: a project's own, a session's or a
            // task's; else none.
            Action::NewWorktree => {
                let project = self.selected_project(data).flatten().map(|p| p.id);
                return Some(vec![Out::Popup {
                    view: View::Worktree,
                    project,
                }]);
            }
            Action::NewGroup | Action::Move | Action::Rename | Action::DeleteGroup => {
                return self.tree_key(action, data, ctx);
            }
            Action::Archive => {
                let q = session?.session.id.to_string();
                return Some(vec![Out::Send(Op::SessionArchive { qs: vec![q] })]);
            }
            Action::Close => {
                let row = session?;
                let question = format!("close {}? y/N", tree::name(row));
                let q = row.session.id.to_string();
                return Some(self.confirm(question, Op::SessionClose { q }));
            }
            Action::Restart => {
                let row = session.filter(|r| r.adopted)?;
                let question = format!("restart {} under moa? y/N", tree::name(row));
                let q = row.session.id.to_string();
                return Some(self.confirm(question, Op::SessionRestart { q }));
            }
            // Only the terminals view's keys: it takes them before this.
            Action::Note | Action::Timeout => return None,
            Action::Done | Action::Drop => {
                let Item::Task(id) = selected? else {
                    return None;
                };
                // On the day face a done task is a todo again.
                let reopens = self.shown() == View::Today
                    && data
                        .tasks
                        .get(&id)
                        .is_some_and(|t| t.status == TaskStatus::Done);
                let status = match action {
                    Action::Drop => TaskStatus::Dropped,
                    _ if reopens => TaskStatus::Todo,
                    _ => TaskStatus::Done,
                };
                return Some(vec![Out::Send(Op::TaskSet(TaskSet {
                    id: id.0,
                    status: Some(status.as_str().to_string()),
                    ..TaskSet::default()
                }))]);
            }
            Action::OffToday => {
                let Item::Task(id) = selected? else {
                    return None;
                };
                return Some(vec![Out::Send(Op::TaskSet(TaskSet {
                    id: id.0,
                    not_today: true,
                    ..TaskSet::default()
                }))]);
            }
            Action::DayPopup => return Some(vec![day_popup()]),
            // `Tab` flips the plan panel between the day and the big picture, from the top.
            Action::Face => {
                self.face()?;
                self.ui.face = match self.ui.face {
                    Face::Day => Face::Big,
                    Face::Big => Face::Day,
                };
                self.list = ListState::default();
                self.hover = None;
            }
            // The big picture's keys act on the selected row's group: a project's, or the
            // tasks' with none.
            Action::Expand | Action::Collapse | Action::Shelve => {
                if self.shown() != View::Plan {
                    return None;
                }
                let group = plan::group_of(selected.as_ref()?, data)?;
                match action {
                    Action::Expand => {
                        self.ui.plan_open.insert(group);
                    }
                    // The group's own row stays listed: the selection moves to it.
                    Action::Collapse => {
                        self.ui.plan_open.remove(&group);
                        // Holds: the next refresh's `reselect` follows the item, not the index.
                        self.select(&group.item());
                    }
                    _ => return Some(self.shelve(group, data)),
                }
            }
            // `y` and `n` answer a suggestion; on any other row `n` is a new session. A card
            // with choices (coach 3) is answered in the console: here `n` is its not now, and
            // `y` says where to choose.
            Action::Yes | Action::No => {
                let Item::Suggestion(id) = selected? else {
                    return None;
                };
                let choices = data
                    .suggestions
                    .get(&id)
                    .is_some_and(|s| !s.choices.is_empty());
                if choices && action == Action::Yes {
                    return Some(self.say(CHOICES_IN_CONSOLE));
                }
                if choices {
                    return Some(vec![Out::Send(Op::SuggestionChoose {
                        id: id.0,
                        choice: "n".into(),
                    })]);
                }
                let answer = if action == Action::Yes {
                    Answer::Yes
                } else {
                    Answer::No
                };
                return Some(vec![Out::Send(Op::SuggestionAnswer {
                    id: Some(id.0),
                    answer,
                })]);
            }
            Action::NextTab | Action::PrevTab | Action::Tab(_) => {
                if self.view != View::Picture {
                    return None;
                }
                let n = picture::TABS.len();
                let tab = self.ui.tab % n;
                let next = match action {
                    Action::NextTab => (tab + 1) % n,
                    Action::PrevTab => (tab + n - 1) % n,
                    Action::Tab(d) => usize::from(d).clamp(1, n) - 1,
                    _ => tab,
                };
                // The new tab opens at its top, its first item selected; the shown tab's
                // digit leaves it as it is.
                if next != tab {
                    self.ui.tab = next;
                    self.list = ListState::default();
                    self.hover = None;
                }
            }
        }
        // A move through the list: nothing to send.
        Some(Vec::new())
    }
}

/// The day's popup, over the tab you're on.
fn day_popup() -> Out {
    Out::Popup {
        view: View::Day,
        project: None,
    }
}

/// A y/N question as it fits `w` cells: a long one loses the end of its text, never its
/// `? y/N`, so what is being asked stays clear.
fn fit_question(question: &str, w: usize) -> String {
    match question.strip_suffix(QUESTION_END) {
        Some(head) if text::width(question) > w && w > text::width(QUESTION_END) => {
            let room = w.saturating_sub(text::width(QUESTION_END));
            format!("{}{QUESTION_END}", text::ellipsize(head, room))
        }
        _ => text::ellipsize(question, w),
    }
}
