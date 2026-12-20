//! The console (B6): moa's conversation, the newest at the bottom. Your prompts, and the
//! session reports and yeses each carried (K12, D1); moa's turns, each under a header and
//! behind a gutter (what an automatic prompt carried, its answers as Markdown, its thoughts,
//! tool calls, plans and notes, its permission requests as cards you answer, K12, the cards
//! moa's core writes, K7, and its suggestions as cards you answer, D7); the sessions' events,
//! one line per session (B3); your commands' cards; errors; and a separator where the thread
//! changes (B2). A row it can't read is one dim line (B10): nothing here panics, whatever the
//! daemon sends.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Range, RangeInclusive};

use moa_core::UtcMs;
use moa_core::central::feed::{BY_MOA, kind};
use moa_core::central::wire::PermKind;
use moa_core::console::{COMMANDS, permission_args};
use moa_core::live::DisplayState;
use moa_core::model::{
    CLOSED_IGNORED, SessionId, SuggestionId, SuggestionStatus, YES_DONE, YES_TOLD, YES_WAITING,
};
use moa_core::op::PermAnswer;
use moa_core::publish::{EventRow, FeedRow, MoaRow};
use moa_core::state::EventWhat;
use moa_core::time::local_format;
use serde_json::Value;

use crate::ctx::Ctx;
use crate::data::{Data, SessionRow};
use crate::editor::Editor;
use crate::line::{Button, Line, Span, Tone};
use crate::markdown::{self, button_span};
use crate::text::{self, clean, cut, cut_spans, ellipsize, width, wrap_spans};
use crate::views::{animates, by_newest, label, spinner, state_glyph};

/// The results of a yes that went as planned: a suggestion's card says nothing more of them.
const YES_WENT_WELL: [&str; 3] = [YES_DONE, YES_WAITING, YES_TOLD];
/// What a moa turn draws in front of each of its lines.
const GUTTER: &str = "│ ";
/// What a card draws in front of each line of its reply.
const CARD_GUTTER: &str = "┊ ";
/// The most rows the bar wraps onto (B5).
pub const BAR_ROWS: usize = 3;
/// A run of tool calls longer than this shows only its last this many.
const TOOLS_SHOWN: usize = 3;

/// A command's reply, kept in the panel that sent it: never saved, and moa never sees it (B4).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Card {
    pub at: UtcMs,
    /// The command as typed, `/` first.
    pub line: String,
    /// The reply's text, as Markdown.
    pub text: String,
}

/// What the console keeps in its panel: the rows paged in from before the topic's tail (B2),
/// the cards of the commands sent from it, the errors it was told of, with when; its focused
/// button, its input line and history (B7), where its feed is scrolled to (B8, F15), what it
/// waits on, and when it last showed each error (B10).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConsoleUi {
    pub older: BTreeMap<i64, FeedRow>,
    pub cards: Vec<Card>,
    pub errors: Vec<(UtcMs, String)>,
    /// The button Tab is on, as an index into `ConsoleView.buttons`: that one is drawn
    /// reversed, and no other, whatever its command. It holds for one build;
    /// [`focused`](ConsoleUi::focused) finds the button again in the next.
    pub focus: Option<u16>,
    /// The focused button, as a rebuild finds it again.
    pub focused: Option<Focused>,
    /// The input line.
    pub draft: Editor,
    /// What Up and Down step through, taken when Up was first pressed ([`history`]).
    pub history: Vec<String>,
    /// The entry of `history` the input shows; `None` while it shows the draft.
    pub hist_at: Option<usize>,
    /// The draft as it was when Up was first pressed: Down past the newest entry brings it
    /// back.
    pub kept: String,
    /// The lines typed here and sent, with when, oldest first: the history has them before
    /// their rows come.
    pub sent: Vec<(UtcMs, String)>,
    /// The view follows the newest line (B8).
    pub follow: bool,
    /// While it doesn't: the line at its bottom (F15).
    pub anchor: Option<Anchor>,
    /// How many lines were below the view when it was last scrolled: more are new.
    pub below: usize,
    /// A request a key made, until its tag is known ([`Panel::sent`](crate::panel::Panel::sent)).
    pub asked: Option<Asked>,
    /// The requests sent, by tag, until their replies come.
    pub waits: BTreeMap<u64, Asked>,
    /// A page came back short: there is nothing older to ask for.
    pub exhausted: bool,
    /// When each error text was last drawn (B10).
    pub shown: HashMap<String, UtcMs>,
    /// The data's revision when the topic's rows were last kept in `older`.
    pub kept_at: Option<u64>,
    /// The palette's chosen entry.
    pub pick: usize,
    /// The draft Esc closed the palette at: it stays shut until the draft changes.
    pub closed: Option<String>,
    /// The rows the last build gave the palette: none, and it is as good as closed.
    pub palette_rows: u16,
    /// The permission requests answered from here that moa's state still has waiting: y, a
    /// and n skip them (K12).
    pub answered: BTreeSet<i64>,
    /// The suggestions answered by their card's button, by id, with the status and answer
    /// time the topic showed then: until it shows another, the card draws no buttons (D7).
    pub pressed: BTreeMap<i64, (SuggestionStatus, Option<UtcMs>)>,
    /// The rows a drag over the feed marks, until the next click, key or wheel.
    pub selection: Option<Selection>,
}

/// A drag over the feed's rows: from the row pressed to the row the pointer is on, as body
/// rows on screen, so rows that arrive meanwhile don't move it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    /// The body row the button went down on.
    pub from: usize,
    /// The body row the pointer is on, or was on when the button came up.
    pub to: usize,
    /// The pointer has left the row it went down on: the rows are marked.
    pub dragged: bool,
    /// The button is still down.
    pub held: bool,
    /// The feed's top line when the button came up: once the feed scrolls from it, the
    /// marking goes.
    pub top: usize,
}

impl Selection {
    /// The body rows it marks, top first; none until the pointer has left `from`.
    pub fn rows(&self) -> Option<RangeInclusive<usize>> {
        self.dragged
            .then(|| self.from.min(self.to)..=self.from.max(self.to))
    }
}

impl Default for ConsoleUi {
    fn default() -> ConsoleUi {
        ConsoleUi {
            older: BTreeMap::new(),
            cards: Vec::new(),
            errors: Vec::new(),
            focus: None,
            focused: None,
            draft: Editor::default(),
            history: Vec::new(),
            hist_at: None,
            kept: String::new(),
            sent: Vec::new(),
            follow: true,
            anchor: None,
            below: 0,
            asked: None,
            waits: BTreeMap::new(),
            exhausted: false,
            shown: HashMap::new(),
            kept_at: None,
            pick: 0,
            closed: None,
            palette_rows: 0,
            answered: BTreeSet::new(),
            pressed: BTreeMap::new(),
            selection: None,
        }
    }
}

/// A request the console sent, and what its reply is for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Asked {
    /// `console.page` for `n` rows (B2).
    Page { n: u16 },
    /// A prompt, typed in the input or pressed, at `at`.
    Prompt {
        text: String,
        at: UtcMs,
        typed: bool,
    },
    /// A command, typed or pressed at `at`: its reply is a card (B4).
    Command {
        line: String,
        at: UtcMs,
        typed: bool,
    },
    /// An answer to a permission request (`/permission`, K12), typed or pressed at `at`, or
    /// to a suggestion by its card's button (D7): its reply makes no card, as the request's or
    /// the suggestion's own card says it.
    Answer {
        to: Answered,
        line: String,
        at: UtcMs,
        typed: bool,
    },
}

/// What an [`Asked::Answer`] answers, by id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answered {
    Permission(i64),
    Suggestion(i64),
}

/// A line of the console, as a rebuild finds it again (F15): by the row drawn at or above
/// it, and how many lines below that row's first it is (above, when negative: a line before
/// every row). `row` is `None` only when no row is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Anchor {
    pub row: Option<i64>,
    pub offset: isize,
}

/// A focused button, as a rebuild finds it again: where it is, and its command.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Focused {
    /// Its line; `None` for the strip's and the bar's.
    pub line: Option<Anchor>,
    /// For the strip's and the bar's: which of their buttons it is, the strip's first.
    pub nth: usize,
    pub command: String,
}

/// The lines a feed of a given height shows: `lines[top..end]`, under an `↑ N more` line when
/// `more` (the lines above) isn't 0; `new` lines came below since it was scrolled up.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Window {
    pub top: usize,
    pub end: usize,
    pub more: usize,
    pub new: usize,
}

/// The console's lines, and the buttons their spans press.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ConsoleView {
    pub lines: Vec<Line>,
    /// The bar under the input (B5), one or more lines of buttons.
    pub bar: Vec<Line>,
    /// moa's inbox's "needs you" strip, above the head line ([`strip`]): none in the
    /// cockpit's console.
    pub strip: Vec<Line>,
    /// The buttons of `lines` first, then the bar's, then the strip's: a span's `button`
    /// indexes this.
    pub buttons: Vec<Button>,
    /// Each row drawn, by id, with its first own line (after a separator or a turn's header
    /// before it): both in order.
    pub starts: Vec<(i64, usize)>,
    /// The first line of each thing drawn (a row, a run of tool calls, a session's line, a
    /// command's card, an error), in order: the first Tab takes the first button of the
    /// newest one in sight with any.
    pub blocks: Vec<usize>,
}

impl ConsoleView {
    /// The buttons Tab walks (F26), as indexes into `buttons`, in reading order (top to
    /// bottom, left to right): the strip's, those of the `visible` lines, then the bar's; a
    /// button drawn over several lines once, where it starts.
    pub fn order(&self, visible: Range<usize>) -> Vec<u16> {
        let from = visible.start.min(self.lines.len());
        let to = visible.end.min(self.lines.len()).max(from);
        let mut seen = BTreeSet::new();
        self.strip
            .iter()
            .chain(&self.lines[from..to])
            .chain(&self.bar)
            .flat_map(|l| l.spans.iter().filter_map(|s| s.button))
            .filter(|b| seen.insert(*b))
            .collect()
    }

    /// The button Tab (BTab when `back`) goes to from `from` (F26): the next in
    /// [`order`](ConsoleView::order), wrapping at both ends. From none, or one out of sight,
    /// the newest visible text button: the first in sight of the newest thing drawn (a row,
    /// a card…, [`blocks`](ConsoleView::blocks)) with one in sight, so a card whose buttons
    /// wrap gives its first, never its last. Else the first in order: the strip's, else the
    /// bar's.
    pub fn tab(&self, visible: Range<usize>, from: Option<u16>, back: bool) -> Option<u16> {
        let order = self.order(visible.clone());
        let n = order.len();
        match from.and_then(|f| order.iter().position(|b| *b == f)) {
            Some(i) if back => Some(order[(i + n - 1) % n]),
            Some(i) => Some(order[(i + 1) % n]),
            None => {
                let from = visible.start.min(self.lines.len());
                let to = visible.end.min(self.lines.len()).max(from);
                let first = |l: &Line| l.spans.iter().find_map(|s| s.button);
                let newest = (from..to).rev().find(|i| first(&self.lines[*i]).is_some());
                let newest = newest.and_then(|lowest| {
                    let block = self.blocks.partition_point(|b| *b <= lowest);
                    let top = block
                        .checked_sub(1)
                        .map_or(from, |i| self.blocks[i].max(from));
                    self.lines[top..=lowest].iter().find_map(first)
                });
                newest.or_else(|| order.first().copied())
            }
        }
    }

    /// Draws `focus` reversed, and no other button.
    pub fn set_focus(&mut self, focus: Option<u16>) {
        for span in self
            .lines
            .iter_mut()
            .chain(&mut self.bar)
            .chain(&mut self.strip)
            .flat_map(|l| &mut l.spans)
        {
            if span.button.is_some() {
                span.reversed = focus.is_some() && span.button == focus;
            }
        }
    }

    /// Line `line`, as a rebuild finds it again.
    pub fn anchor(&self, line: usize) -> Anchor {
        let below = self.starts.partition_point(|(_, start)| *start <= line);
        let (id, start) = match (below.checked_sub(1), self.starts.first()) {
            (Some(i), _) => self.starts[i],
            (None, Some(first)) => *first,
            (None, None) => {
                return Anchor {
                    row: None,
                    offset: isize::try_from(line).unwrap_or(isize::MAX),
                };
            }
        };
        Anchor {
            row: Some(id),
            offset: signed(line) - signed(start),
        }
    }

    /// The line `anchor` stands for in this build, within the lines; `None` when there are
    /// none. A row no longer drawn gives the first line of the next one drawn, else the last
    /// line.
    pub fn line_of(&self, anchor: &Anchor) -> Option<usize> {
        let last = self.lines.len().checked_sub(1)?;
        let line = match anchor.row {
            None => anchor.offset,
            Some(id) => match self.starts.binary_search_by_key(&id, |(r, _)| *r) {
                Ok(i) => signed(self.starts[i].1) + anchor.offset,
                Err(i) => self.starts.get(i).map_or(signed(last), |s| signed(s.1)),
            },
        };
        Some(usize::try_from(line).unwrap_or(0).min(last))
    }

    /// Button `button` of this build, as the next finds it again.
    pub fn focused(&self, button: u16) -> Option<Focused> {
        let command = self.buttons.get(usize::from(button))?.command.clone();
        let has = |l: &Line| l.spans.iter().any(|s| s.button == Some(button));
        if let Some(line) = self.lines.iter().position(has) {
            return Some(Focused {
                line: Some(self.anchor(line)),
                nth: 0,
                command,
            });
        }
        let nth = self.fixed_buttons().position(|b| b == button)?;
        Some(Focused {
            line: None,
            nth,
            command,
        })
    }

    /// The button `focused` was, in this build: the one with its command on its line or
    /// nearest it (the strip's or the bar's, at its place or else the first), or none.
    pub fn find(&self, focused: &Focused) -> Option<u16> {
        let same = |b: &u16| {
            self.buttons
                .get(usize::from(*b))
                .is_some_and(|b| b.command == focused.command)
        };
        let Some(anchor) = &focused.line else {
            let bar: Vec<u16> = self.fixed_buttons().collect();
            let at = bar.get(focused.nth).copied().filter(same);
            return at.or_else(|| bar.into_iter().find(same));
        };
        let line = self.line_of(anchor)?;
        self.lines
            .iter()
            .enumerate()
            .flat_map(|(i, l)| l.spans.iter().filter_map(move |s| Some((i, s.button?))))
            .filter(|(_, b)| same(b))
            .min_by_key(|(i, _)| i.abs_diff(line))
            .map(|(_, b)| b)
    }

    /// The buttons that don't scroll with the feed: the strip's, then the bar's.
    fn fixed_buttons(&self) -> impl Iterator<Item = u16> + '_ {
        self.strip
            .iter()
            .chain(&self.bar)
            .flat_map(|l| l.spans.iter().filter_map(|s| s.button))
    }
}

fn signed(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

impl ConsoleUi {
    /// What a feed `rows` lines high shows of `view` (B8, F15): its newest lines while it
    /// follows, else those up to its anchor; never fewer than fill it. The `↑ N more` line
    /// takes the top row when lines are above.
    pub fn window(&self, view: &ConsoleView, rows: usize) -> Window {
        let n = view.lines.len();
        let anchored = self.anchor.as_ref().and_then(|a| view.line_of(a));
        let end = match (self.follow, anchored) {
            (false, Some(line)) => line + 1,
            _ => n,
        };
        let end = end.clamp(n.min(rows), n);
        let top = if end <= rows {
            0
        } else if rows < 2 {
            end - rows
        } else {
            end - (rows - 1)
        };
        Window {
            top,
            end,
            more: if rows < 2 { 0 } else { top },
            new: if self.follow {
                0
            } else {
                (n - end).saturating_sub(self.below)
            },
        }
    }

    /// Scrolls the feed `by` lines (up when negative) from where it is: at the newest line it
    /// follows again; elsewhere it anchors there.
    pub fn scroll(&mut self, view: &ConsoleView, rows: usize, by: isize) {
        let n = view.lines.len();
        let end = self
            .window(view, rows)
            .end
            .saturating_add_signed(by)
            .clamp(n.min(rows), n);
        self.follow = end == n;
        self.anchor = (!self.follow).then(|| view.anchor(end.saturating_sub(1)));
        self.below = n - end;
    }

    /// The feed follows its newest line again.
    pub fn to_bottom(&mut self) {
        self.follow = true;
        self.anchor = None;
        self.below = 0;
    }

    /// Whether a page of older rows is asked for, or on its way.
    pub fn paging(&self) -> bool {
        self.waits_on(|a| matches!(a, Asked::Page { .. }))
    }

    /// Whether a request `is` matches is asked for, or on its way.
    pub fn waits_on(&self, is: impl Fn(&Asked) -> bool) -> bool {
        self.asked.as_ref().is_some_and(&is) || self.waits.values().any(is)
    }
}

/// What Up and Down step through (B7), oldest first: the text of every prompt you typed, in
/// the rows loaded (moa's own, F20, are left out), and the lines sent here that no row has
/// (commands, and prompts whose rows haven't come), each at its time; one entry for a line
/// typed twice in a row.
pub fn history(data: &Data, ui: &ConsoleUi) -> Vec<String> {
    let typed: Vec<(i64, String)> = rows(data, ui)
        .into_values()
        .filter(|r| r.kind == kind::YOU && !r.automatic)
        .filter_map(|r| Some((r.at, r.body.get("text")?.as_str()?.to_string())))
        .collect();
    let mut all = typed.clone();
    all.extend(
        ui.sent
            .iter()
            .filter(|(_, s)| !typed.iter().any(|(_, t)| t == s))
            .map(|(at, s)| (at.0, s.clone())),
    );
    // Stable: rows keep their order, and a line sent keeps its place among the others.
    all.sort_by_key(|(at, _)| *at);
    let mut all: Vec<String> = all.into_iter().map(|(_, s)| s).collect();
    all.dedup();
    all
}

/// How many sessions moa's inbox's strip lists before `N more`.
pub const STRIP_SHOWN: usize = 5;

/// The question moa's inbox asks while the keep-awake switch does.
pub const KEEP_AWAKE_ASK: &str = "keep the machine awake while agents work?";

/// moa's inbox's "needs you" strip (the console in a popup). While the keep-awake switch
/// asks, it starts with [`KEEP_AWAKE_ASK`] and two buttons, `☕ keep awake`
/// (`/caffeinate on`) and `not now` (`/caffeinate no`), the text cut first to keep them.
/// Then a dim `needs you`, and a line for each session waiting on you or asking you
/// something, most urgent first (by `DisplayState`, then the newest seen), at most
/// [`STRIP_SHOWN`], then `N more` for the rest. Each line is the session's glyph, its name
/// and why, cut to leave room for a button that goes to it (`/focus <id>`), as the tree's
/// Enter does; the buttons join `buttons`. None when nothing needs you.
pub fn strip(data: &Data, ctx: &Ctx, buttons: &mut Vec<Button>, width: u16) -> Vec<Line> {
    let w = usize::from(width);
    let mut lines: Vec<Line> = data
        .caffeinate
        .asking
        .then(|| keep_awake(buttons, w))
        .into_iter()
        .collect();
    lines.extend(needs_you(data, ctx, buttons, w));
    lines
}

/// The keep-awake question, `w` cells wide: its text, ellipsized to leave its two buttons
/// whole while they fit.
fn keep_awake(buttons: &mut Vec<Button>, w: usize) -> Line {
    let mut spans = vec![Span::new(KEEP_AWAKE_ASK, Tone::Ask)];
    for (label, command) in [
        ("☕ keep awake", "/caffeinate on"),
        ("not now", "/caffeinate no"),
    ] {
        let press = Button {
            label: label.into(),
            command: command.into(),
        };
        if let Some(button) = button_span(buttons, press, false) {
            spans.push(Span::new(" ", Tone::Text));
            spans.push(button);
        }
    }
    let room = w.saturating_sub(text::spans_width(&spans[1..]));
    spans[0].text = ellipsize(KEEP_AWAKE_ASK, room);
    Line::new(cut_spans(spans, w))
}

/// The sessions part of [`strip`].
fn needs_you(data: &Data, ctx: &Ctx, buttons: &mut Vec<Button>, w: usize) -> Vec<Line> {
    let mut rows: Vec<&SessionRow> = data
        .sessions
        .values()
        .filter(|r| {
            matches!(
                r.display_state,
                DisplayState::Waiting | DisplayState::Question
            )
        })
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    rows.sort_by(|a, b| a.display_state.cmp(&b.display_state).then(by_newest(a, b)));
    let mut lines = vec![Line::plain(cut("needs you", w), Tone::Dim)];
    for row in rows.iter().take(STRIP_SHOWN) {
        let tone = match row.display_state {
            DisplayState::Waiting => Tone::Warn,
            _ => Tone::Ask,
        };
        let glyph = format!("{} ", state_glyph(row.display_state, ctx.tick));
        let press = Button {
            label: "↩ answer".into(),
            command: format!("/focus {}", row.session.id),
        };
        let Some(button) = button_span(buttons, press, false) else {
            break;
        };
        let room = w.saturating_sub(text::width(&glyph) + 1 + text::width(&button.text));
        let name = ellipsize(&label(row), room);
        let why = clean(&row.why);
        let left = room.saturating_sub(text::width(&name) + 3);
        let mut spans = vec![Span::new(glyph, tone), Span::bold(name, tone)];
        if !why.trim().is_empty() && left > 0 {
            spans.push(dim(&format!(" · {}", ellipsize(&why, left))));
        }
        spans.push(Span::new(" ", Tone::Text));
        spans.push(button);
        let mut line = Line::new(cut_spans(spans, w));
        line.animated = animates(row.display_state);
        lines.push(line);
    }
    let more = rows.len().saturating_sub(STRIP_SHOWN);
    if more > 0 {
        lines.push(Line::plain(cut(&format!("{more} more"), w), Tone::Dim));
    }
    lines
}

/// `↑ N more`, dim, in `width` cells.
pub fn more(n: usize, width: u16) -> Line {
    Line::plain(cut(&format!("↑ {n} more"), usize::from(width)), Tone::Dim)
}

/// The head line (B9): moa's thread and state, `◷ N for moa` while session reports wait for
/// it (K12), and `↓ N new` when `new` lines came below a view scrolled up. While a permission
/// request waits, the state is `⚠ answer y/a/n`, the keys offered by the request y, a and n
/// answer: the oldest but those `answered` from here (K12). `up` is whether the panel's
/// connection is. The thread goes first when the width is short, then the end of the rest.
/// While moa thinks it says Esc cancels.
pub fn head(
    data: &Data,
    ctx: &Ctx,
    up: bool,
    answered: &BTreeSet<i64>,
    new: usize,
    width: u16,
) -> Line {
    head_with(data, ctx, up, answered, new, width, ESC_CANCELS)
}

/// What the head line says cancels moa's turn while it thinks: Esc, in the cockpit's console.
pub const ESC_CANCELS: &str = " Esc cancels";
/// The same in moa's inbox, whose Esc closes it.
pub const STOP_CANCELS: &str = " /stop cancels";

/// [`head`], saying `cancels` while moa thinks.
pub fn head_with(
    data: &Data,
    ctx: &Ctx,
    up: bool,
    answered: &BTreeSet<i64>,
    new: usize,
    width: u16,
    cancels: &str,
) -> Line {
    let moa = live(data, up);
    let phase = moa.map_or("off", |m| m.phase.as_str());
    let waiting = waiting(data, up, answered);
    let mut spans = match phase {
        _ if !up => vec![dim("connecting…")],
        _ if let Some(waiting) = &waiting => {
            let keys: Vec<String> = waiting
                .offered
                .iter()
                .map(|a| answer_key(*a).to_string())
                .collect();
            let answer = format!("⚠ answer {}", keys.join("/"));
            let mut spans = vec![Span::new(answer.trim_end(), Tone::Warn)];
            if phase == "thinking" {
                spans.push(dim(cancels));
            }
            spans
        }
        "off" => vec![dim("○ off · type to start moa")],
        "starting" => vec![Span::new("◌ starting", Tone::Work)],
        "thinking" => vec![
            Span::new(format!("{} thinking…", spinner(ctx.tick)), Tone::Work),
            dim(cancels),
        ],
        "ready" => vec![Span::new("● ready", Tone::Ok)],
        "failed" => {
            let why = moa
                .and_then(|m| m.why.as_deref())
                .map(clean)
                .filter(|w| !w.trim().is_empty())
                .unwrap_or_else(|| "failed".to_string());
            vec![fail(&format!("✗ {why}"))]
        }
        other => vec![dim(&clean(other))],
    };
    if let Some(queued) = moa.map(|m| m.queued).filter(|q| *q > 0) {
        spans.push(dim(&format!(" · ◷ {queued} for moa")));
    }
    if new > 0 {
        spans.push(dim(" · "));
        spans.push(Span::new(format!("↓ {new} new"), Tone::Work));
    }
    if let Some(thread) = moa.and_then(|m| m.thread.as_deref()) {
        let thread: String = clean(thread).chars().take(8).collect();
        let thread = dim(&format!("thread {thread} · "));
        if text::width(&thread.text) + text::spans_width(&spans) <= usize::from(width) {
            spans.insert(0, thread);
        }
    }
    let mut line = Line::new(cut_spans(spans, usize::from(width)));
    line.animated = up && phase == "thinking" && waiting.is_none();
    line
}

/// The key that answers a waiting request with `answer`, as its card's button shows it:
/// `[y once]`, `[a always]`, `[n no]`.
fn answer_key(answer: PermAnswer) -> char {
    match answer {
        PermAnswer::Once => 'y',
        PermAnswer::Always => 'a',
        PermAnswer::No => 'n',
    }
}

/// The answer key `c` gives, if it is one.
pub fn answer_of(c: char) -> Option<PermAnswer> {
    PermAnswer::ALL.into_iter().find(|a| answer_key(*a) == c)
}

/// The line a card's button sends to answer request `id` (the hidden `/permission`).
pub fn answer_line(id: i64, answer: PermAnswer) -> String {
    format!("/permission {id} {}", answer.name())
}

/// The line a suggestion card's button sends: `/suggestion yes|later|no ID` (D7).
fn suggestion_line(word: &str, id: i64) -> String {
    format!("/suggestion {word} {id}")
}

/// Whether `c` answers a choice card (coach 3): `1`–`9` for its choices in order, `n` for
/// not now.
pub fn choice_key(c: char) -> bool {
    matches!(c, '1'..='9' | 'n')
}

/// The line a choice card's button, or its key, sends: `/suggestion answer ID KEY`, KEY a
/// [`choice_key`].
pub fn choice_line(id: i64, key: char) -> String {
    format!("/suggestion answer {id} {key}")
}

/// The choice card `line` answers, when it is a [`choice_line`].
pub fn choice_answer(line: &str) -> Option<i64> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let ["/suggestion", "answer", id, key] = &words[..] else {
        return None;
    };
    let mut chars = key.chars();
    let one_key = chars.next().is_some_and(choice_key) && chars.next().is_none();
    if !one_key {
        return None;
    }
    id.parse().ok()
}

/// The suggestion `line` answers, when it is a [`suggestion_line`] or a [`choice_line`].
pub fn suggestion_answer(line: &str) -> Option<i64> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match &words[..] {
        ["/suggestion", "yes" | "later" | "no", id] => id.parse().ok(),
        _ => choice_answer(line),
    }
}

/// The request `line` answers, when it is an [`answer_line`].
pub fn answer_id(line: &str) -> Option<i64> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let ["/permission", args @ ..] = &words[..] else {
        return None;
    };
    permission_args(args).map(|(id, _)| id)
}

/// The options of a `permission` row's body.
fn options(body: &Value) -> impl Iterator<Item = &Value> {
    body.get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The answers a `permission` row's body offers, in [`PermAnswer::ALL`]'s order.
fn offered(body: &Value) -> Vec<PermAnswer> {
    let kinds: Vec<&str> = options(body)
        .filter_map(|o| o.get("kind")?.as_str())
        .collect();
    PermAnswer::ALL
        .into_iter()
        .filter(|a| a.kinds().iter().any(|k| kinds.contains(&k.name())))
        .collect()
}

/// The oldest of moa's agent's permission requests waiting for your answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Waiting {
    /// Its `feed` row.
    pub id: i64,
    /// The answers it offers; all of them when its row isn't loaded (moa's core refuses one it
    /// doesn't).
    pub offered: Vec<PermAnswer>,
}

/// moa's state while the panel's connection is `up`; with it down, what it last said may be
/// stale.
fn live(data: &Data, up: bool) -> Option<&MoaRow> {
    data.moa.as_ref().filter(|_| up)
}

/// The requests waiting for your answer, oldest first: moa's `asking`, and none while the
/// panel's connection is down (K12). Their cards have buttons, and y, a and n answer them.
pub fn asking(data: &Data, up: bool) -> &[i64] {
    live(data, up).map_or(&[], |m| m.asking.as_slice())
}

/// The request y, a and n answer (K12): the oldest in [`asking`] but those in `skip`, if
/// any.
pub fn waiting(data: &Data, up: bool, skip: &BTreeSet<i64>) -> Option<Waiting> {
    let id = *asking(data, up).iter().find(|id| !skip.contains(id))?;
    let offered = data
        .feed
        .get(&id)
        .map_or_else(|| PermAnswer::ALL.to_vec(), |r| offered(&r.body));
    Some(Waiting { id, offered })
}

/// What the input line says while it is empty.
const INPUT_HINT: &str = "ask moa, or / for commands";

/// The input line (B7), `width` cells: `› ` and the draft with the cursor in sight, or a dim
/// hint while it is empty; and the cursor's column.
pub fn input(ui: &ConsoleUi, width: u16) -> (Line, usize) {
    let w = usize::from(width);
    let lead = Span::new("› ", Tone::You);
    let room = w.saturating_sub(text::width(&lead.text));
    let (text, at) = ui.draft.view(room);
    let rest = if ui.draft.text.is_empty() {
        Span::new(INPUT_HINT, Tone::Dim)
    } else {
        Span::bold(text, Tone::Text)
    };
    let line = Line::new(cut_spans(vec![lead, rest], w));
    (line, (w - room) + at)
}

/// The most rows the palette shows (B11).
pub const PALETTE_ROWS: usize = 8;

/// One thing the palette offers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Choice {
    pub label: String,
    pub help: String,
    /// What Tab puts in the word's place.
    pub insert: String,
    /// More is typed after it, so the palette stays open (a command's name).
    pub chain: bool,
}

/// The palette (B11, spec 6.11): the commands for a `/word`; the live sessions' titles after
/// `/resume`, `/focus`, `/close` and each argument of `/archive`; the layouts' names after
/// `/layout apply` and `/layout show`. `from` is the byte where the word being typed starts.
/// It narrows as the word grows, and is `None` while it offers nothing, while the draft isn't
/// a command, or after Esc closed it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Palette {
    pub from: usize,
    pub entries: Vec<Choice>,
}

pub fn palette(data: &Data, ui: &ConsoleUi) -> Option<Palette> {
    let t = ui.draft.text.as_str();
    // It completes the last word, so it shows only while the cursor is at the end.
    if !t.starts_with('/') || ui.closed.as_deref() == Some(t) || !ui.draft.at_end() {
        return None;
    }
    let Some(sp) = t.find(char::is_whitespace) else {
        let word = t[1..].to_lowercase();
        let entries: Vec<Choice> = COMMANDS
            .iter()
            .filter(|c| !c.hidden && c.name.starts_with(&word))
            .map(|c| Choice {
                label: format!("/{}", c.name),
                help: c.help.to_string(),
                insert: format!("/{} ", c.name),
                chain: true,
            })
            .take(PALETTE_ROWS)
            .collect();
        return (!entries.is_empty()).then_some(Palette { from: 0, entries });
    };
    let from = t
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let word = t[from..].trim_start_matches(['\'', '"']).to_lowercase();
    let done: Vec<&str> = t[sp..from].split_whitespace().collect();
    let entries = match (&t[1..sp], done.as_slice()) {
        ("resume" | "focus" | "close", []) | ("archive", _) => sessions(data, &word),
        ("layout", ["apply" | "show"]) => layouts(data, &word),
        _ => Vec::new(),
    };
    (!entries.is_empty()).then_some(Palette { from, entries })
}

/// The live sessions (not archived) whose name or id has `word`, the latest first; Tab puts
/// in the id, quoted if the shell would split it.
fn sessions(data: &Data, word: &str) -> Vec<Choice> {
    let mut live: Vec<&SessionRow> = data
        .sessions
        .values()
        .filter(|r| r.session.archived_at.is_none())
        .collect();
    live.sort_by_key(|r| std::cmp::Reverse(r.session.activity_at));
    live.into_iter()
        .filter_map(|r| {
            let (name, id) = (label(r), r.session.id.to_string());
            (name.to_lowercase().contains(word) || id.starts_with(word)).then(|| Choice {
                label: name,
                help: r.handle.clone(),
                insert: shell_words::quote(&clean(&id)).into_owned(),
                chain: false,
            })
        })
        .take(PALETTE_ROWS)
        .collect()
}

/// The layouts whose name has `word`, in their order.
fn layouts(data: &Data, word: &str) -> Vec<Choice> {
    let mut all: Vec<_> = data.layouts.values().collect();
    all.sort_by_key(|l| l.index);
    all.into_iter()
        .filter(|l| l.name.to_lowercase().contains(word))
        .map(|l| Choice {
            label: clean(&l.name),
            help: if l.current { "current" } else { "" }.to_string(),
            insert: shell_words::quote(&clean(&l.name)).into_owned(),
            chain: false,
        })
        .take(PALETTE_ROWS)
        .collect()
}

/// The palette's `rows` lines, `width` cells: the chosen entry reversed, kept in sight when
/// the screen has fewer rows than entries.
pub fn palette_lines(p: &Palette, pick: usize, rows: usize, width: u16) -> Vec<Line> {
    let w = usize::from(width);
    let pick = pick.min(p.entries.len().saturating_sub(1));
    let first = (pick + 1).saturating_sub(rows);
    p.entries
        .iter()
        .enumerate()
        .skip(first)
        .take(rows)
        .map(|(i, e)| {
            let chosen = i == pick;
            let mut spans = vec![
                Span::bold(format!("  {}", clean(&e.label)), Tone::Text),
                Span::new(format!("  {}", clean(&e.help)), Tone::Dim),
            ];
            for span in &mut spans {
                span.reversed = chosen;
            }
            Line::new(cut_spans(spans, w))
        })
        .collect()
}

/// The text of `view`'s lines `rows` (those past the end left out), as copied: each line's
/// text without the turn's gutter or a card's and without trailing spaces, joined by
/// newlines; a wrapped line joins the one above it with one space instead (with nothing when
/// it carries on a word broken mid-word), and a line of buttons only is left out.
pub fn copied_text(view: &ConsoleView, rows: Range<usize>) -> String {
    let end = rows.end.min(view.lines.len());
    let start = rows.start.min(end);
    let mut out: Vec<String> = Vec::new();
    // Whether the line above was copied: a wrapped line joins only that one.
    let mut joins = false;
    for line in &view.lines[start..end] {
        let spans = unguttered(line);
        let mut drawn = spans
            .iter()
            .filter(|s| !s.text.trim().is_empty())
            .peekable();
        if drawn.peek().is_some() && drawn.all(|s| s.button.is_some()) {
            joins = false;
            continue;
        }
        let text: String = spans.iter().map(|s| s.text.as_str()).collect();
        let text = text.trim_end();
        match out.last_mut() {
            Some(above) if line.more && joins => {
                if !line.broken {
                    above.push(' ');
                }
                // A wrapped line repeats its block's prefix (a quote's `│ `, a list's
                // indent), which the line above already has.
                let lead = spans.iter().take_while(|s| prefix(s)).count();
                let rest: String = spans[lead..].iter().map(|s| s.text.as_str()).collect();
                above.push_str(rest.trim());
            }
            _ if line.more => out.push(text.trim_start().to_string()),
            _ => out.push(text.to_string()),
        }
        joins = true;
    }
    out.join("\n")
}

/// Whether `span` is part of a markdown block's prefix: spaces, or a quote's dim `│` marks.
fn prefix(span: &Span) -> bool {
    span.button.is_none()
        && (span.text.trim().is_empty()
            || (span.tone == Tone::Dim && span.text.chars().all(|c| c == '│' || c == ' ')))
}

/// `line`'s spans after the turn's gutter and a card's, as [`behind`] puts them in front.
fn unguttered(line: &Line) -> &[Span] {
    let mut spans = line.spans.as_slice();
    for gutter in [GUTTER, CARD_GUTTER] {
        if let Some((first, rest)) = spans.split_first()
            && first.tone == Tone::Dim
            && first.button.is_none()
            && first.text.trim_end() == gutter.trim_end()
        {
            spans = rest;
        }
    }
    spans
}

/// moa's `n`th reply from the last (1 is the last) in the topic's rows, as moa wrote it. A
/// reply is the text of every `moa` row of one turn (the rows after a `you` row, or from the
/// first, up to the next `you` row), joined by a blank line as the turn's own reply joins
/// them; the rows between (tool calls, notes) are left out. A turn with no text is no reply.
pub fn reply_text(data: &Data, n: usize) -> Option<String> {
    let mut turns: Vec<Vec<&str>> = vec![Vec::new()];
    for row in data.feed.values() {
        if row.kind == kind::YOU {
            turns.push(Vec::new());
        } else if row.kind == kind::MOA
            && let Some(text) = row.body.get("text").and_then(Value::as_str)
            && !text.is_empty()
            && let Some(turn) = turns.last_mut()
        {
            turn.push(text);
        }
    }
    let mut replies = turns.iter().rev().filter(|t| !t.is_empty());
    Some(replies.nth(n.checked_sub(1)?)?.join("\n\n"))
}

/// The button drawn at cell `col` of `line`, if any.
pub fn button_at(line: &Line, col: usize) -> Option<u16> {
    let mut at = 0;
    for span in &line.spans {
        let end = at + width(&span.text);
        if col < end {
            return span.button;
        }
        at = end;
    }
    None
}

/// The button moa's text makes of inline `code` (B13): a `/command` the console knows (its
/// own text), or `moactl resume|focus|open|close|archive SESSION` with no flag (`[↩ name]`,
/// the session's name as it is now; the id for one not known). `None` for any other code.
pub fn find(data: &Data, code: &str) -> Option<Button> {
    let code = code.trim();
    if code.contains(char::is_control) {
        return None;
    }
    if let Some(rest) = code.strip_prefix('/') {
        let name = rest.split_whitespace().next()?;
        let known = COMMANDS.iter().any(|c| c.name == name);
        return known.then(|| Button {
            label: code.to_string(),
            command: code.to_string(),
        });
    }
    let words: Vec<&str> = code.split_whitespace().collect();
    let [moactl, verb, who] = words[..] else {
        return None;
    };
    // No flag, and nothing a shell would read otherwise.
    let id = !who.starts_with('-')
        && who
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if moactl != "moactl" || !id {
        return None;
    }
    let known = match verb {
        // `moactl open` takes a folder: only a session's id is a session.
        "open" => who.parse::<SessionId>().is_ok(),
        "resume" | "focus" | "close" | "archive" => true,
        _ => false,
    };
    if !known {
        return None;
    }
    let name = session_named(data, who).map_or_else(|| who.to_string(), session_name);
    Some(Button {
        label: format!("↩ {}", ellipsize(&name, 40)),
        command: format!("/{verb} {who}"),
    })
}

/// The session `who` names: its id, or the start of it (4 characters or more) or its handle.
fn session_named<'a>(data: &'a Data, who: &str) -> Option<&'a SessionRow> {
    if let Ok(id) = who.parse::<SessionId>() {
        return data.sessions.get(&id);
    }
    data.sessions
        .values()
        .find(|r| r.handle == who || (who.len() >= 4 && r.session.id.to_string().starts_with(who)))
}

/// `Project · title`, or what [`label`] says when it lacks either.
fn session_name(row: &SessionRow) -> String {
    let title = row.session.title.as_deref().map(clean).unwrap_or_default();
    let project = row.project.as_deref().map(clean).unwrap_or_default();
    if title.trim().is_empty() || project.trim().is_empty() {
        label(row)
    } else {
        format!("{project} · {title}")
    }
}

/// The console's lines, none wider than `width` cells. `up` is whether the panel's
/// connection is: while it is down no permission card waits.
pub fn build(data: &Data, ctx: &Ctx, ui: &ConsoleUi, up: bool, width: u16) -> ConsoleView {
    let mut draw = Draw {
        data,
        ctx,
        pressed: &ui.pressed,
        up,
        width: usize::from(width),
        lines: Vec::new(),
        buttons: Vec::new(),
        thread: None,
        turn: None,
        held: Vec::new(),
        last: Last::Nothing,
        starts: Vec::new(),
        blocks: Vec::new(),
    };
    let entries = entries(data, ui);
    let mut i = 0;
    while i < entries.len() {
        if let Entry::Row(first) = entries[i]
            && first.kind == kind::TOOL
        {
            // A run of tool calls, in one thread, with nothing between them.
            let run: Vec<&FeedRow> = entries[i..]
                .iter()
                .map_while(|e| match e {
                    Entry::Row(r) if r.kind == kind::TOOL && r.thread == first.thread => Some(*r),
                    _ => None,
                })
                .collect();
            i += run.len();
            draw.tools(&run);
            continue;
        }
        draw.entry(&entries[i]);
        i += 1;
    }
    draw.end_turn();
    let bar = draw.bar();
    let mut view = ConsoleView {
        lines: draw.lines,
        bar,
        strip: Vec::new(),
        buttons: draw.buttons,
        starts: draw.starts,
        blocks: draw.blocks,
    };
    view.set_focus(ui.focus);
    view
}

/// One thing the console shows, in the order it shows them.
#[derive(Clone, Copy)]
enum Entry<'a> {
    Row(&'a FeedRow),
    Event(Folded),
    Card(&'a Card),
    Error(&'a str),
}

/// A session's events folded into its one line (B3): the newest, and when it is `Finished`,
/// how many turns it finished since it last started or needed you, from when.
#[derive(Clone, Copy)]
struct Folded {
    session: SessionId,
    what: EventWhat,
    at: i64,
    turns: usize,
    since: Option<i64>,
}

/// Each session's line, but none for one whose newest event is `Asleep`.
fn folded(events: &BTreeMap<u64, EventRow>) -> Vec<Folded> {
    let mut by: BTreeMap<SessionId, Folded> = BTreeMap::new();
    for e in events.values() {
        let f = by.entry(e.session).or_insert(Folded {
            session: e.session,
            what: e.what,
            at: e.at,
            turns: 0,
            since: None,
        });
        f.what = e.what;
        f.at = e.at;
        match e.what {
            EventWhat::Started | EventWhat::NeedsYou => {
                f.turns = 0;
                f.since = None;
            }
            EventWhat::Finished => {
                f.turns += 1;
                f.since.get_or_insert(e.at);
            }
            EventWhat::Ended | EventWhat::Asleep => {}
        }
    }
    by.into_values()
        .filter(|f| f.what != EventWhat::Asleep)
        .collect()
}

/// The rows, paged-in ones and the topic's merged by id: an overlap shows once, as the topic
/// has it.
fn rows<'a>(data: &'a Data, ui: &'a ConsoleUi) -> BTreeMap<i64, &'a FeedRow> {
    let mut rows: BTreeMap<i64, &FeedRow> = ui.older.iter().map(|(id, r)| (*id, r)).collect();
    rows.extend(data.feed.iter().map(|(id, r)| (*id, r)));
    rows
}

/// The rows ([`rows`]), in id order; the session lines, cards and errors each placed before
/// the first row after their time.
fn entries<'a>(data: &'a Data, ui: &'a ConsoleUi) -> Vec<Entry<'a>> {
    let rows = rows(data, ui);
    let mut others: Vec<(i64, Entry)> = folded(&data.events)
        .into_iter()
        .map(|f| (f.at, Entry::Event(f)))
        .chain(ui.cards.iter().map(|c| (c.at.0, Entry::Card(c))))
        .chain(
            ui.errors
                .iter()
                .map(|(at, e)| (at.0, Entry::Error(e.as_str()))),
        )
        .collect();
    others.sort_by_key(|(at, _)| *at);
    let mut others = others.into_iter().peekable();
    let mut out = Vec::new();
    for row in rows.into_values() {
        while let Some((_, e)) = others.next_if(|(at, _)| *at < row.at) {
            out.push(e);
        }
        out.push(Entry::Row(row));
    }
    out.extend(others.map(|(_, e)| e));
    out
}

/// A moa turn: from a `you` row, or a row of moa's with none before it, to the next `you`
/// row or a thread change.
struct Turn {
    /// Its prompt was moa's own.
    automatic: bool,
    /// Its header is drawn.
    headed: bool,
}

/// What was drawn last, for the blank lines between blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Nothing,
    Row,
    Separator,
    Event,
    Card,
    Error,
}

struct Draw<'a> {
    data: &'a Data,
    ctx: &'a Ctx,
    /// [`ConsoleUi::pressed`]: those cards draw no buttons.
    pressed: &'a BTreeMap<i64, (SuggestionStatus, Option<UtcMs>)>,
    /// The panel's connection is up.
    up: bool,
    width: usize,
    lines: Vec<Line>,
    buttons: Vec<Button>,
    /// The thread of the last row.
    thread: Option<&'a str>,
    turn: Option<Turn>,
    /// The session lines, cards and errors whose time falls inside the turn: drawn right after it.
    held: Vec<Entry<'a>>,
    last: Last,
    /// Each row drawn, by id, with its first own line: after what [`Draw::enter`] draws
    /// before it, which a page arriving can change (F15).
    starts: Vec<(i64, usize)>,
    /// [`ConsoleView::blocks`].
    blocks: Vec<usize>,
}

impl<'a> Draw<'a> {
    fn entry(&mut self, entry: &Entry<'a>) {
        match entry {
            Entry::Row(row) => {
                self.enter(row);
                self.starts.push((row.id, self.lines.len()));
                self.blocks.push(self.lines.len());
                if row.kind != kind::YOU {
                    let lines = self.row(row, self.room());
                    self.push_row(lines);
                } else if !row.automatic {
                    let lines = self.row(row, self.width);
                    self.lines.extend(lines);
                    self.last = Last::Row;
                } else {
                    // An automatic prompt: its text is what it carried (D1), and it says so
                    // under the header as soon as it is sent.
                    let mut said = Vec::new();
                    if let Some((id, from)) = ask(row) {
                        said.push(format!("moa answers {from}'s ask #{id}"));
                    }
                    if opening(row) {
                        said.push("moa opens the day".to_string());
                    }
                    let ids = yeses(row);
                    if !ids.is_empty() {
                        said.push(format!("moa acts on your yes to {}", id_list(&ids)));
                    }
                    if let Some(n) = carried(row) {
                        said.push(format!("moa is reading {}…", session_reports(n)));
                    }
                    if !said.is_empty() {
                        self.header(row.at);
                        let room = self.room();
                        let lines = said
                            .iter()
                            .flat_map(|t| hanging(dim("· "), vec![dim(t)], room))
                            .collect();
                        self.push_row(lines);
                    }
                }
            }
            other => {
                if self.turn.is_some() {
                    self.held.push(*other);
                } else {
                    self.other(other);
                }
            }
        }
    }

    /// A session's line, a card or an error, at its place between turns.
    fn other(&mut self, entry: &Entry<'a>) {
        // Before the blank line above it, which has no button.
        self.blocks.push(self.lines.len());
        match entry {
            Entry::Row(_) => {}
            Entry::Event(f) => self.session(f),
            Entry::Card(card) => {
                self.gap();
                self.card(card);
                self.last = Last::Card;
            }
            Entry::Error(text) => {
                if self.last != Last::Error {
                    self.gap();
                }
                let lines = hanging(fail("✗ "), vec![fail(&clean(text))], self.width);
                self.lines.extend(lines);
                self.last = Last::Error;
            }
        }
    }

    /// A run of tool calls: when longer than [`TOOLS_SHOWN`], a count of the rest, then the
    /// last ones.
    fn tools(&mut self, run: &[&'a FeedRow]) {
        let Some(first) = run.first() else {
            return;
        };
        self.enter(first);
        let at = self.lines.len();
        self.starts.extend(run.iter().map(|r| (r.id, at)));
        self.blocks.push(at);
        let hidden = run.len().saturating_sub(TOOLS_SHOWN);
        if hidden > 0 {
            let calls = if hidden == 1 { "call" } else { "calls" };
            let more = format!("⚙ {hidden} more tool {calls}");
            let line = Line::plain(cut(&more, self.room()), Tone::Dim);
            self.push_row(vec![line]);
        }
        for row in &run[hidden..] {
            let lines = self.row(row, self.room());
            self.push_row(lines);
        }
    }

    /// Before `row`: the turn ends at a `you` row or a thread change, and a separator marks
    /// the change. A `you` row starts a turn; the first other row starts one when none is
    /// open, and draws the turn's header.
    fn enter(&mut self, row: &'a FeedRow) {
        let new_thread = self.thread.is_some_and(|t| t != row.thread);
        if new_thread || row.kind == kind::YOU {
            self.end_turn();
        }
        if new_thread {
            self.gap();
            self.separator(row);
        }
        self.thread = Some(&row.thread);
        if row.kind == kind::YOU {
            if !row.automatic {
                self.gap();
            }
            self.turn = Some(Turn {
                automatic: row.automatic,
                headed: false,
            });
            return;
        }
        if !matches!(self.last, Last::Row | Last::Separator) {
            self.gap();
        }
        self.header(row.at);
    }

    /// The turn's header, `◆ moa  HH:MM` at `at` (`· on its own` when its prompt was moa's),
    /// unless it is drawn; it opens a turn when none is.
    fn header(&mut self, at: i64) {
        let turn = self.turn.get_or_insert(Turn {
            automatic: false,
            headed: false,
        });
        if turn.headed {
            return;
        }
        turn.headed = true;
        let automatic = turn.automatic;
        if automatic {
            self.gap();
        }
        let at = local_format(UtcMs(at), &self.ctx.tz, "%H:%M");
        let mut spans = vec![Span::bold(format!("◆ moa  {at}"), Tone::Brain)];
        if automatic {
            spans.push(Span::new(" · on its own", Tone::Dim));
        }
        self.lines.push(Line::new(cut_spans(spans, self.width)));
    }

    /// The turn is over: what was held while it ran is drawn.
    fn end_turn(&mut self) {
        self.turn = None;
        for entry in std::mem::take(&mut self.held) {
            self.other(&entry);
        }
    }

    /// A session's line, after a blank line unless another session's is just above.
    fn session(&mut self, f: &Folded) {
        if self.last != Last::Event {
            self.gap();
        }
        self.event(f);
        self.last = Last::Event;
    }

    /// `── Fri 13 Nov · thread 0193b4f0 ──`, at `row`'s day.
    fn separator(&mut self, row: &FeedRow) {
        let day = local_format(UtcMs(row.at), &self.ctx.tz, "%a %d %b");
        let thread: String = clean(&row.thread).chars().take(8).collect();
        let text = format!("── {day} · thread {thread} ──");
        self.lines
            .push(Line::plain(cut(&text, self.width), Tone::Dim));
        self.last = Last::Separator;
    }

    /// The cells a row's own text has: the width, less the gutter in a turn.
    fn room(&self) -> usize {
        if self.gutters() {
            self.width - width(GUTTER)
        } else {
            self.width
        }
    }

    /// Rows draw behind the gutter: they are in a turn, and it leaves them room.
    fn gutters(&self) -> bool {
        self.turn.is_some() && self.width > width(GUTTER)
    }

    /// A row's lines, behind the gutter in a turn.
    fn push_row(&mut self, lines: Vec<Line>) {
        if self.gutters() {
            self.lines.extend(behind(GUTTER, lines));
        } else {
            self.lines.extend(lines);
        }
        self.last = Last::Row;
    }

    /// A row's lines, `room` cells wide; one dim line when its body isn't what its kind needs,
    /// or its kind isn't one.
    fn row(&mut self, row: &FeedRow, room: usize) -> Vec<Line> {
        let text = row.body.get("text").and_then(Value::as_str);
        let lines = match row.kind.as_str() {
            kind::YOU => text.map(|t| {
                let you = |s: &str| Span::new(s, Tone::You);
                let mut lines = hanging(you("› "), vec![you(&clean(t))], room);
                let opens = opening(row).then(|| "· opens the day".to_string());
                let ids = yeses(row);
                let yes =
                    (!ids.is_empty()).then(|| format!("· with your yes to {}", id_list(&ids)));
                let reports = carried(row).map(|n| format!("· with {}", session_reports(n)));
                for with in opens.into_iter().chain(yes).chain(reports) {
                    lines.extend(hanging(Span::new("  ", Tone::Text), vec![dim(&with)], room));
                }
                lines
            }),
            kind::MOA => text.map(|t| {
                let (w, data) = (u16::try_from(room).unwrap_or(u16::MAX), self.data);
                markdown::render(t, w, &mut self.buttons, &|code| find(data, code))
            }),
            // Its first line that isn't blank; nothing when every line is.
            kind::THOUGHT => text.map(|t| {
                let mut lines = t.lines().map(|l| clean(l).trim().to_string());
                let Some(first) = lines.find(|l| !l.is_empty()) else {
                    return Vec::new();
                };
                let first = cut(&first, room.saturating_sub(2));
                let line = Span::new(format!("{first} …"), Tone::Dim);
                vec![Line::new(cut_spans(vec![line], room))]
            }),
            kind::TOOL => self.tool(row, room).map(|line| vec![line]),
            kind::PLAN => plan(row, room),
            kind::SYSTEM => text.map(|t| hanging(dim("· "), vec![dim(&clean(t))], room)),
            kind::ERROR => text.map(|t| hanging(fail("✗ "), vec![fail(&clean(t))], room)),
            kind::PERMISSION => self.permission(row, room),
            kind::CARD => self.core_card(row, room),
            kind::SUGGESTION => self.suggestion(row, room),
            _ => None,
        };
        lines.unwrap_or_else(|| {
            let text = format!("· an entry moa couldn't show (#{})", row.id);
            vec![Line::plain(cut(&text, room), Tone::Dim)]
        })
    }

    /// `⚙ <title>: <command>` and how the call went: `✓`, `✗`, `⊘`, or the spinner while it
    /// runs. `None` without a title.
    fn tool(&self, row: &FeedRow, room: usize) -> Option<Line> {
        let title = row.body.get("title")?.as_str()?;
        // The input is the agent's JSON, as text (cut, so it may not parse).
        let input = match row.body.get("input") {
            Some(Value::String(s)) => serde_json::from_str(s).ok(),
            other => other.cloned(),
        };
        let command = input
            .as_ref()
            .and_then(|i: &Value| i.get("command"))
            .and_then(Value::as_str);
        let (mark, animated) = match row.state.as_deref() {
            Some("completed") => (Some(Span::new("✓", Tone::Ok)), false),
            Some("failed") => (Some(fail("✗")), false),
            Some("cancelled") => (Some(Span::new("⊘", Tone::Dim)), false),
            Some("pending" | "in_progress") => {
                (Some(Span::new(spinner(self.ctx.tick), Tone::Work)), true)
            }
            _ => (None, false),
        };
        let mut spans = vec![
            Span::new("⚙ ", Tone::Dim),
            Span::new(clean(title), Tone::Text),
        ];
        if let Some(command) = command {
            spans.push(Span::new(format!(": {}", clean(command)), Tone::Dim));
        }
        let mark_w = mark.as_ref().map_or(0, |m| width(&m.text) + 1);
        let mut spans = cut_spans(spans, room.saturating_sub(mark_w));
        if let Some(mark) = mark {
            spans.push(Span::new(" ", Tone::Text));
            spans.push(mark);
        }
        let mut line = Line::new(cut_spans(spans, room));
        line.animated = animated;
        Some(line)
    }

    /// A permission request (K12). While it waits: `⚠ moa asks: <title>`, then behind the
    /// card's gutter a button for each answer it offers and the name moa's agent gives
    /// `always`. Answered: `✓ allowed once`, `✓ allowed always` or `✗ refused`, and its title (and
    /// ` · moa took the silence as a no` when moa refused it for you);
    /// `⊘ not answered` when it was cancelled, or is `pending` with nothing waiting on it (a
    /// restart lost it). `None` without a title.
    fn permission(&mut self, row: &FeedRow, room: usize) -> Option<Vec<Line>> {
        let title = clean(row.body.get("title")?.as_str()?);
        let waits =
            row.state.as_deref() == Some("pending") && asking(self.data, self.up).contains(&row.id);
        if !waits {
            let (glyph, done, tone) = match row.state.as_deref() {
                Some("allow_once") => ("✓ ", "allowed once", Tone::Ok),
                Some("allow_always") => ("✓ ", "allowed always", Tone::Ok),
                Some("reject_once" | "reject_always") => ("✗ ", "refused", Tone::Fail),
                _ => ("⊘ ", "not answered", Tone::Dim),
            };
            let mut spans = vec![Span::new(format!("{done}: {title}"), tone)];
            // moa answered it for you: the row says it took the silence as a no.
            if row.body.get("by").and_then(Value::as_str) == Some(BY_MOA) {
                spans.push(dim(" · moa took the silence as a no"));
            }
            return Some(hanging(Span::new(glyph, tone), spans, room));
        }
        let warn = |s: &str| Span::new(s, Tone::Warn);
        let mut lines = hanging(warn("⚠ "), vec![warn(&format!("moa asks: {title}"))], room);
        if room <= width(CARD_GUTTER) {
            return Some(lines);
        }
        let inner = room - width(CARD_GUTTER);
        let buttons = self.button_spans(offered(&row.body).into_iter().map(|answer| Button {
            label: format!("{} {}", answer_key(answer), answer.name()),
            command: answer_line(row.id, answer),
        }));
        let mut card: Vec<Line> = Vec::new();
        if !buttons.is_empty() {
            card.extend(wrap_spans(&buttons, inner).into_iter().map(Line::new));
        }
        let always = options(&row.body)
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(PermKind::AllowAlways.name()))
            .and_then(|o| o.get("name")?.as_str())
            .map(clean)
            .filter(|name| !name.trim().is_empty());
        if let Some(name) = always {
            card.extend(hanging(dim("always: "), vec![dim(&name)], inner));
        }
        lines.extend(behind(CARD_GUTTER, card));
        Some(lines)
    }

    /// A session's folded line (B3). When it needs you or finished a turn: a button to go to
    /// it, and while auto is off its last line under it (under a start or an end that line
    /// may be stale; with auto on, moa reads the session reports and says what matters, K12).
    fn event(&mut self, f: &Folded) {
        let row = self.data.sessions.get(&f.session);
        let name = row.map_or_else(|| f.session.to_string().chars().take(8).collect(), label);
        let (glyph, rest, press) = match f.what {
            EventWhat::Started => (Span::new("▶ ", Tone::Work), " started".to_string(), None),
            EventWhat::Ended => (Span::new("○ ", Tone::Dim), " ended".to_string(), None),
            EventWhat::NeedsYou => (
                Span::new("⚠ ", Tone::Warn),
                " needs you".to_string(),
                Some("↩ answer"),
            ),
            EventWhat::Finished => {
                let since = f.since.unwrap_or(f.at);
                let since = local_format(UtcMs(since), &self.ctx.tz, "%H:%M");
                let turns = if f.turns == 1 { "turn" } else { "turns" };
                let rest = format!(" · {} {turns} since {since}", f.turns);
                (Span::new("● ", Tone::Ok), rest, Some("↩ open"))
            }
            EventWhat::Asleep => return,
        };
        let mut spans = vec![Span::new(name, Tone::Text), Span::new(rest, Tone::Dim)];
        let button = press.and_then(|label| {
            let button = Button {
                label: label.to_string(),
                command: format!("/focus {}", f.session),
            };
            button_span(&mut self.buttons, button, false)
        });
        if let Some(button) = button {
            spans.push(Span::new(" ", Tone::Text));
            spans.push(button);
        }
        self.lines.extend(hanging(glyph, spans, self.width));
        let why = row.map(|r| clean(&r.why)).unwrap_or_default();
        // moa's state unsure (the link down): nothing is hidden.
        let auto = live(self.data, self.up).is_some_and(|m| m.auto);
        if press.is_some() && !auto && !why.trim().is_empty() {
            let spans = vec![Span::new("  ", Tone::Text), Span::new(why, Tone::Dim)];
            self.lines.push(Line::new(cut_spans(spans, self.width)));
        }
    }

    /// `▸ <command>`, then its reply as Markdown behind the card's gutter.
    fn card(&mut self, card: &Card) {
        let head = vec![Span::new(clean(&card.line), Tone::Dim)];
        let lines = self.carded(Span::new("▸ ", Tone::Dim), head, &card.text, self.width);
        self.lines.extend(lines);
    }

    /// A card moa's core wrote (K7), drawn as a command's card is: `▸ moa's turn was stuck`,
    /// `▸ moa's account failed`, `▸ an ask for moa` (A9), or `▸ moa` for a card this build
    /// doesn't know (Warn), then its text. `None` without a text.
    fn core_card(&mut self, row: &FeedRow, room: usize) -> Option<Vec<Line>> {
        let text = row.body.get("text")?.as_str()?;
        let head = match row.body.get("what").and_then(Value::as_str) {
            Some("watchdog") => "moa's turn was stuck",
            Some("account") => "moa's account failed",
            Some("ask") => "an ask for moa",
            _ => "moa",
        };
        let warn = |s: &str| Span::new(s, Tone::Warn);
        Some(self.carded(warn("▸ "), vec![warn(head)], text, room))
    }

    /// moa's suggestion (D7, D10), as the suggestions topic has it now: answered anywhere,
    /// it is redrawn. Open or later: `✦ moa suggests` (` · #ID TITLE`, its task's, cut to the
    /// width; ` · later`), its text as Markdown behind the card's gutter, then its buttons. A
    /// plain card says what yes runs (or that it can't run its actions) over `[yes] [later]
    /// [no]`, with no `[yes]` when it can't. A choice card (coach 3) has a button per choice,
    /// `[1 LABEL]` to `[9 LABEL]`, then `[n not now]`; flagged, its choices that run actions
    /// have none, and a line says so. Answered: `✓ yes: <text>` or `✓ chose LABEL: <text>`,
    /// with `but: <result>` unless that is one of [`YES_WENT_WELL`]; `✗ no: <text>`; closed,
    /// `· not now: <text>` or `· replaced: <text>`. One the topic hasn't got, or whose status
    /// this build doesn't know: `✦ suggestion #N: <text>`, the row's text. `None` without an
    /// id, or without a text from either.
    fn suggestion(&mut self, row: &FeedRow, room: usize) -> Option<Vec<Line>> {
        let id = row.body.get("id")?.as_i64()?;
        let Some(s) = self.data.suggestions.get(&SuggestionId(id)) else {
            let text = clean(row.body.get("text")?.as_str()?);
            let text = dim(&format!("suggestion #{id}: {text}"));
            return Some(hanging(dim("✦ "), vec![text], room));
        };
        let text = clean(&s.text);
        let later = match s.status {
            SuggestionStatus::Open => false,
            SuggestionStatus::Later => true,
            SuggestionStatus::Accepted => {
                let ok = |t: &str| Span::new(t, Tone::Ok);
                let said = match s.chosen.as_deref() {
                    Some(label) => format!("chose {}: {text}", clean(label)),
                    None => format!("yes: {text}"),
                };
                let mut lines = hanging(ok("✓ "), vec![ok(&said)], room);
                let result = s.result.as_deref().map(clean);
                if let Some(but) = result.filter(|r| !YES_WENT_WELL.contains(&r.as_str())) {
                    let but = vec![dim(&format!("but: {but}"))];
                    lines.extend(hanging(Span::new("  ", Tone::Text), but, room));
                }
                return Some(lines);
            }
            SuggestionStatus::Rejected => {
                return Some(hanging(dim("✗ "), vec![dim(&format!("no: {text}"))], room));
            }
            SuggestionStatus::Closed => {
                let why = if s.result.as_deref() == Some(CLOSED_IGNORED) {
                    "replaced"
                } else {
                    "not now"
                };
                return Some(hanging(
                    dim("· "),
                    vec![dim(&format!("{why}: {text}"))],
                    room,
                ));
            }
        };
        let brain = |t: &str| Span::new(t, Tone::Brain);
        let lead = brain("✦ ");
        let mut head = vec![brain("moa suggests")];
        if let Some(task) = s.task_id {
            let title = self.data.tasks.get(&task).map(|t| clean(&t.title));
            let named = title.map_or_else(|| format!("#{task}"), |t| format!("#{task} {t}"));
            head.extend([dim(" · "), Span::new(named, Tone::Text)]);
        }
        if later {
            head.push(dim(" · later"));
        }
        if s.task_id.is_some() {
            head = cut_spans(head, room.saturating_sub(width(&lead.text)));
        }
        let mut lines = self.carded(lead, head, &s.text, room);
        if room <= width(CARD_GUTTER) {
            return Some(lines);
        }
        let inner = room - width(CARD_GUTTER);
        let mut card = Vec::new();
        let runs = s.actions_invalid.is_none();
        if !s.choices.is_empty() {
            if !runs {
                let why = dim("some choices can't run their actions");
                card.push(Line::new(cut_spans(vec![why], inner)));
            }
            if !self.pressed.contains_key(&id) {
                // Numbered in the card's order: a choice without a button keeps its number.
                let numbered = s.choices.iter().zip('1'..='9');
                let choices = numbered.filter(|(c, _)| runs || c.actions.is_empty());
                let buttons = choices
                    .map(|(c, key)| (format!("{key} {}", c.label), key))
                    .chain([("n not now".to_string(), 'n')])
                    .map(|(label, key)| Button {
                        label,
                        command: choice_line(id, key),
                    });
                card.extend(self.wrapped_buttons(buttons, inner));
            }
            lines.extend(behind(CARD_GUTTER, card));
            return Some(lines);
        }
        if !runs {
            card.push(Line::new(cut_spans(
                vec![dim("yes can't run its actions")],
                inner,
            )));
        } else if !s.actions.is_empty() {
            let actions: Vec<String> = s.actions.iter().map(|a| clean(&a.line())).collect();
            card.extend(hanging(
                dim("yes runs: "),
                vec![dim(&actions.join("; "))],
                inner,
            ));
        }
        if self.pressed.contains_key(&id) {
            // Answered from here: its answer is on the way.
            lines.extend(behind(CARD_GUTTER, card));
            return Some(lines);
        }
        let words = ["yes", "later", "no"].into_iter();
        let buttons = self.button_spans(words.filter(|w| runs || *w != "yes").map(|word| Button {
            label: word.to_string(),
            command: suggestion_line(word, id),
        }));
        card.extend(wrap_spans(&buttons, inner).into_iter().map(Line::new));
        lines.extend(behind(CARD_GUTTER, card));
        Some(lines)
    }

    /// `buttons`, each pushed on the build's ([`button_span`]), as spans a space apart.
    fn button_spans(&mut self, buttons: impl IntoIterator<Item = Button>) -> Vec<Span> {
        let mut spans = Vec::new();
        for button in buttons {
            if let Some(span) = button_span(&mut self.buttons, button, false) {
                if !spans.is_empty() {
                    spans.push(Span::new(" ", Tone::Text));
                }
                spans.push(span);
            }
        }
        spans
    }

    /// `buttons` as lines `w` cells wide, a space apart: one that fits a line moves whole to
    /// the next when it doesn't fit beside the others, and one wider than a line takes lines
    /// of its own, its label wrapped, never cut (a choice's label can be 40 characters).
    fn wrapped_buttons(
        &mut self,
        buttons: impl IntoIterator<Item = Button>,
        w: usize,
    ) -> Vec<Line> {
        let mut rows: Vec<Vec<Span>> = Vec::new();
        let mut run: Vec<Span> = Vec::new();
        for button in buttons {
            let Some(span) = button_span(&mut self.buttons, button, false) else {
                continue;
            };
            if width(&span.text) <= w {
                if !run.is_empty() {
                    run.push(Span::new(" ", Tone::Text));
                }
                run.push(span);
                continue;
            }
            if !run.is_empty() {
                rows.extend(wrap_spans(&std::mem::take(&mut run), w));
            }
            let index = span.button;
            let label = Span {
                button: None,
                ..span.clone()
            };
            for row in wrap_spans(&[label], w) {
                let text: String = row.iter().map(|s| s.text.as_str()).collect();
                rows.push(vec![Span {
                    text,
                    button: index,
                    ..span.clone()
                }]);
            }
        }
        if !run.is_empty() {
            rows.extend(wrap_spans(&run, w));
        }
        rows.into_iter().map(Line::new).collect()
    }

    /// `lead` and `head`, then `text` as Markdown behind the card's gutter, `w` cells wide
    /// in all.
    fn carded(&mut self, lead: Span, head: Vec<Span>, text: &str, w: usize) -> Vec<Line> {
        let mut lines = hanging(lead, head, w);
        if w <= width(CARD_GUTTER) {
            return lines;
        }
        let inner = u16::try_from(w - width(CARD_GUTTER)).unwrap_or(u16::MAX);
        let data = self.data;
        let body = markdown::render(text, inner, &mut self.buttons, &|c| find(data, c));
        lines.extend(behind(CARD_GUTTER, body));
        lines
    }

    /// The bar (B5): `data.bar`'s commands as buttons, wrapped to the width on at most
    /// [`BAR_ROWS`] rows, the last ending in `…` when buttons are left out; none when it has
    /// none. Its buttons come after the text's (those left out included, never drawn).
    fn bar(&mut self) -> Vec<Line> {
        let commands = self.data.bar.iter().flat_map(|b| &b.commands);
        let spans = self.button_spans(commands.map(|command| {
            let command = clean(command);
            Button {
                label: command.clone(),
                command,
            }
        }));
        if spans.is_empty() {
            return Vec::new();
        }
        let mut rows = wrap_spans(&spans, self.width);
        if rows.len() > BAR_ROWS {
            rows.truncate(BAR_ROWS);
            // The last row's buttons go from its end until a `…` fits after them.
            let last = rows.last_mut().expect("BAR_ROWS rows");
            while !last.is_empty() && text::spans_width(last) + 2 > self.width {
                last.pop();
            }
            text::trim_end_spans(last);
            let more = if last.is_empty() { "…" } else { " …" };
            last.push(Span::new(more, Tone::Dim));
            *last = cut_spans(std::mem::take(last), self.width);
        }
        rows.into_iter().map(Line::new).collect()
    }

    /// A blank line, unless the last is one or a separator is just above.
    fn gap(&mut self) {
        let blank = self.lines.last().is_none_or(|l| l.text().trim().is_empty());
        if !blank && self.last != Last::Separator {
            self.lines.push(Line::new(Vec::new()));
        }
    }
}

/// A plan's entries, one line each: `☐` pending, `◐` in progress, `☑` done. `None` when it has
/// none, or one without its text.
fn plan(row: &FeedRow, room: usize) -> Option<Vec<Line>> {
    let entries = row.body.get("entries")?.as_array()?;
    if entries.is_empty() {
        return None;
    }
    entries
        .iter()
        .map(|e| {
            let content = e.get("content")?.as_str()?;
            let (glyph, tone) = match e.get("status").and_then(Value::as_str) {
                Some("completed") => ("☑ ", Tone::Ok),
                Some("in_progress") => ("◐ ", Tone::Work),
                _ => ("☐ ", Tone::Dim),
            };
            let spans = vec![
                Span::new(glyph, tone),
                Span::new(clean(content), Tone::Text),
            ];
            Some(Line::new(cut_spans(spans, room)))
        })
        .collect()
}

fn fail(text: &str) -> Span {
    Span::new(text, Tone::Fail)
}

fn dim(text: &str) -> Span {
    Span::new(text, Tone::Dim)
}

/// How many session reports a `you` row carried (K12), when it carried any.
fn carried(row: &FeedRow) -> Option<u64> {
    row.body
        .get("reports")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
}

/// The ask an automatic `you` row answers (A9), by id, and who asked.
fn ask(row: &FeedRow) -> Option<(i64, String)> {
    let ask = row.body.get("ask")?;
    let id = ask.get("id")?.as_i64()?;
    let from = ask.get("from")?.as_str()?;
    Some((id, clean(from)))
}

/// Whether a `you` row opened the day (D1, D3).
fn opening(row: &FeedRow) -> bool {
    row.body.get("opening").and_then(Value::as_bool) == Some(true)
}

/// The suggestions whose yes a `you` row carried (D1), by id.
fn yeses(row: &FeedRow) -> Vec<i64> {
    let ids = row.body.get("yeses").and_then(Value::as_array);
    ids.into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

/// `#12`, `#12 and #14`, `#12, #14 and #15`.
fn id_list(ids: &[i64]) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
    match ids.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `N session reports`, or `1 session report`.
fn session_reports(n: u64) -> String {
    let reports = if n == 1 { "report" } else { "reports" };
    format!("{n} session {reports}")
}

/// `lead`, then `spans` wrapped to the cells left beside it ([`text::hang`]); the wrapped
/// lines start under the text. All of it cut to one line when `lead` leaves no room.
fn hanging(lead: Span, spans: Vec<Span>, w: usize) -> Vec<Line> {
    let lead_w = width(&lead.text);
    if lead_w >= w {
        let mut all = vec![lead];
        all.extend(spans);
        return vec![Line::new(cut_spans(all, w))];
    }
    text::hang(&[lead], &spans, w - lead_w)
        .into_iter()
        .enumerate()
        .map(|(i, (mut front, line, broken))| {
            front.extend(line);
            if i == 0 {
                Line::new(front)
            } else {
                Line {
                    broken,
                    ..Line::wrapped(front)
                }
            }
        })
        .collect()
}

/// `lines`, each behind `gutter` (Dim); a blank line keeps only the gutter's mark.
fn behind(gutter: &str, lines: Vec<Line>) -> Vec<Line> {
    lines
        .into_iter()
        .map(|mut line| {
            let blank = line.text().trim().is_empty();
            line.spans.insert(0, Span::new(gutter, Tone::Dim));
            if blank {
                text::trim_end_spans(&mut line.spans);
            }
            line
        })
        .collect()
}
