//! A view's model: styled lines, each carrying the item it stands for (V2), so another client
//! can lay the same items out its own way.

use std::fmt::Write as _;

use moa_core::UtcMs;
use moa_core::model::{ProjectId, SessionId, SuggestionId, TaskId};

/// What a span means; `moa-tui` maps each to a colour (V12).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tone {
    /// The terminal's default colour, as the frame is drawn (V12): the picture's rule.
    Frame,
    Text,
    Dim,
    Head,
    Group,
    Warn,
    Ask,
    Ok,
    Fail,
    Work,
    Quiet,
    Brain,
    You,
    P0,
    Late,
    Today,
    Soon,
    /// Where the picker's query hits a title or a group: yellow, bold and underlined.
    Hit,
    /// The tree's bar on the session in its window's spot: orange and bold, so it shows.
    Spot,
}

impl Tone {
    /// Its name in a model snapshot.
    pub fn word(self) -> &'static str {
        match self {
            Tone::Frame => "frame",
            Tone::Text => "text",
            Tone::Dim => "dim",
            Tone::Head => "head",
            Tone::Group => "group",
            Tone::Warn => "warn",
            Tone::Ask => "ask",
            Tone::Ok => "ok",
            Tone::Fail => "fail",
            Tone::Work => "work",
            Tone::Quiet => "quiet",
            Tone::Brain => "brain",
            Tone::You => "you",
            Tone::P0 => "p0",
            Tone::Late => "late",
            Tone::Today => "today",
            Tone::Soon => "soon",
            Tone::Hit => "hit",
            Tone::Spot => "spot",
        }
    }
}

/// A run of text in one tone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
    pub bold: bool,
    /// Drawn with its colours swapped: the strip's flash.
    pub reversed: bool,
    /// The button it draws, as an index into its view's buttons; a button's span is never
    /// split across lines. A button wider than its line (a choice card's, in the console)
    /// is drawn as a span on each of its lines, each holding the same index.
    pub button: Option<u16>,
}

impl Span {
    pub fn new(text: impl Into<String>, tone: Tone) -> Span {
        Span::styled(text, tone, false)
    }

    /// The span in bold.
    pub fn bold(text: impl Into<String>, tone: Tone) -> Span {
        Span::styled(text, tone, true)
    }

    /// The span, in bold when `bold`.
    pub fn styled(text: impl Into<String>, tone: Tone, bold: bool) -> Span {
        Span {
            text: text.into(),
            tone,
            bold,
            reversed: false,
            button: None,
        }
    }

    /// Whether `next` can be drawn as part of this span: one style, and neither a button.
    pub fn joins(&self, next: &Span) -> bool {
        self.button.is_none()
            && next.button.is_none()
            && (self.tone, self.bold, self.reversed) == (next.tone, next.bold, next.reversed)
    }

    /// `text` in this span's style, standing for the same button.
    pub fn with_text(&self, text: impl Into<String>) -> Span {
        Span {
            text: text.into(),
            ..*self
        }
    }
}

/// What a button in a view shows and what pressing it sends.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Button {
    pub label: String,
    /// The console line a press sends (`/brief`, `/focus <id>`).
    pub command: String,
}

/// What a selectable line stands for. Keys act on it, never on a row index (V8).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Item {
    Session(SessionId),
    /// A tree node, by its path: a real group, a project's node or `Loose`.
    Group(String),
    Task(TaskId),
    Project(ProjectId),
    /// The big picture's row for the tasks with no project.
    NoProject,
    Suggestion(SuggestionId),
    /// A terminal moa opened, by its tab id (`%N`).
    Term {
        pane: String,
    },
    /// The tree's moa row: it opens moa's inbox.
    Moa,
    /// A conversation of the index no session holds yet (the picker's older ones), by its
    /// id.
    Conversation(String),
    /// A repository the new-worktree popup's walk found, by its folder.
    Repo(String),
    /// The day face's state lines: where today's plan stands. Enter acts on it.
    Day,
}

impl Item {
    /// Its kind's name in a model snapshot.
    pub fn kind(&self) -> &'static str {
        match self {
            Item::Session(_) => "session",
            Item::Group(_) => "group",
            Item::Task(_) => "task",
            Item::Project(_) => "project",
            Item::NoProject => "no project",
            Item::Suggestion(_) => "suggestion",
            Item::Term { .. } => "term",
            Item::Moa => "moa",
            Item::Conversation(_) => "conversation",
            Item::Repo(_) => "repo",
            Item::Day => "day",
        }
    }
}

/// One line of a view.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Line {
    pub spans: Vec<Span>,
    /// The item this line selects; `None` for a heading, a blank, a hint or a wrapped line.
    pub item: Option<Item>,
    /// A wrapped line of the item above: it scrolls and clicks with it.
    pub more: bool,
    /// A wrapped line that carries on a word the line above broke off mid-word (one wider
    /// than the line): a copy joins the two with nothing between.
    pub broken: bool,
    /// Drawn against the right edge, when it fits.
    pub chip: Option<Span>,
    /// It holds a spinner, a blink or a flash: the panel ticks while it is visible (V10).
    pub animated: bool,
    /// The earliest moment its text changes (an age's next step, a flash's end), if any.
    pub changes_at: Option<UtcMs>,
}

impl Line {
    /// A line of these spans, standing for nothing.
    pub fn new(spans: Vec<Span>) -> Line {
        Line {
            spans,
            item: None,
            more: false,
            broken: false,
            chip: None,
            animated: false,
            changes_at: None,
        }
    }

    /// A line of one span.
    pub fn plain(text: impl Into<String>, tone: Tone) -> Line {
        Line::new(vec![Span::new(text, tone)])
    }

    /// A wrapped line of the item above.
    pub fn wrapped(spans: Vec<Span>) -> Line {
        Line {
            more: true,
            ..Line::new(spans)
        }
    }

    /// The line, standing for `item`.
    pub fn with_item(mut self, item: Item) -> Line {
        self.item = Some(item);
        self
    }

    /// The line, with `chip` against the right edge.
    pub fn with_chip(mut self, chip: Span) -> Line {
        self.chip = Some(chip);
        self
    }

    /// Whether a selection can rest on it: it stands for an item and isn't a wrapped line.
    pub fn selectable(&self) -> bool {
        self.item.is_some() && !self.more
    }

    /// Its text, spans joined.
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

fn push_span(out: &mut String, span: &Span) {
    let bold = if span.bold { "*" } else { "" };
    let reversed = if span.reversed { "!" } else { "" };
    let button = span.button.map(|b| format!("#{b}")).unwrap_or_default();
    let _ = write!(
        out,
        "[{}{bold}{reversed}{button}]{}",
        span.tone.word(),
        span.text
    );
}

/// The model snapshot form (V19): one line per `Line`, each span as `[tone]text` (`*` after
/// the tone for bold, then `!` for reversed, then `#N` for button N), the chip in `⟨⟩`, then the item's kind in `‹›`
/// (`‹more›` for a wrapped line).
pub fn debug_lines(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        for span in &line.spans {
            push_span(&mut out, span);
        }
        if let Some(chip) = &line.chip {
            out.push_str(" ⟨");
            push_span(&mut out, chip);
            out.push('⟩');
        }
        if let Some(item) = &line.item {
            let _ = write!(out, "  ‹{}›", item.kind());
        } else if line.more {
            out.push_str("  ‹more›");
        }
        out.push('\n');
    }
    out
}
