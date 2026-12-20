//! The big picture (the spike's `plan()`), collapsed (the coach's spec, section 7): one row
//! per project, with its counts, its most stalled task's days and moa's hint; the projects
//! that need you first, then the most stuck. An opened project lists its open tasks and whose
//! move each one is, steps under their parent. Then the recently active projects with
//! nothing open. A paused project's tasks aren't shown; a session of it waiting on you is.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use moa_core::live::DisplayState;
use moa_core::model::{Priority, ProjectId, ProjectStatus, Task, TaskId, TaskStatus, Who};
use moa_core::stalled::{self, stalled_days};
use moa_core::time::start_of_next_day;
use moa_core::{Now, UtcMs};

use crate::ctx::Ctx;
use crate::data::{Data, SessionRow};
use crate::line::{Item, Line, Span, Tone};
use crate::text::{self, clean, cut, days_left, when};
use crate::views::{ViewUi, spinner, state_glyph};

/// The heading of the tasks with no project.
pub const NO_PROJECT: &str = "-";

/// The cells a project row gives its name (and spinner) before its counts, when it can.
const NAME_COL: usize = 16;

/// One row of the big picture: a project's, or the tasks' with no project (or one moa no
/// longer lists). It keys [`ViewUi::plan_open`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Group {
    Project(ProjectId),
    None,
}

impl Group {
    /// The item of the group's own row.
    pub fn item(self) -> Item {
        match self {
            Group::Project(id) => Item::Project(id),
            Group::None => Item::NoProject,
        }
    }
}

/// The group a project's id puts a row in: the project's, while moa lists it.
fn group_by_id(id: Option<ProjectId>, data: &Data) -> Group {
    match id {
        Some(id) if data.projects.contains_key(&id) => Group::Project(id),
        _ => Group::None,
    }
}

/// A session's group: its project's by id, else the project named like it, else none.
fn session_group(row: &SessionRow, data: &Data) -> Group {
    let by_id = group_by_id(row.session.project_id, data);
    if by_id != Group::None {
        return by_id;
    }
    let Some(name) = row.project.as_deref().map(clean) else {
        return Group::None;
    };
    let named = data.projects.values().find(|p| clean(&p.name) == name);
    named.map_or(Group::None, |p| Group::Project(p.id))
}

/// The group of a project's row, or of a task's or a session's: what opening, closing or
/// shelving acts on from that row. `None` for a row of another kind.
pub fn group_of(item: &Item, data: &Data) -> Option<Group> {
    match item {
        Item::Project(id) => Some(Group::Project(*id)),
        Item::NoProject => Some(Group::None),
        Item::Task(id) => Some(group_by_id(data.tasks.get(id)?.project_id, data)),
        Item::Session(id) => Some(session_group(data.sessions.get(id)?, data)),
        Item::Group(_)
        | Item::Suggestion(_)
        | Item::Term { .. }
        | Item::Moa
        | Item::Conversation(_)
        | Item::Repo(_)
        | Item::Day => None,
    }
}

/// Whether the group is a paused project's: its tasks aren't shown.
fn paused(group: Group, data: &Data) -> bool {
    match group {
        Group::Project(id) => data
            .projects
            .get(&id)
            .is_some_and(|p| p.status == ProjectStatus::Paused),
        Group::None => false,
    }
}

/// Whose move a task is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    You,
    Agent,
    Wait,
}

/// Waiting or blocked, or on someone else, is a wait; an agent's or an active task is the
/// agents'; the rest are yours.
fn kind(t: &Task) -> Kind {
    if t.on_someone_else() {
        Kind::Wait
    } else if t.who == Some(Who::Agent) || t.status == TaskStatus::Active {
        Kind::Agent
    } else {
        Kind::You
    }
}

/// P0 urgent, P1 important, then the rest.
fn prio(t: &Task) -> u8 {
    match t.priority {
        Some(Priority::P0) => 0,
        Some(Priority::P1) => 1,
        _ => 2,
    }
}

/// A due date that sorts after every real one when there is none.
fn due_key(due: Option<Date>) -> Date {
    due.unwrap_or(Date::MAX)
}

/// Open: not done, dropped or an idea.
fn is_open(t: &Task) -> bool {
    t.status.is_open() && t.status != TaskStatus::Idea
}

/// Every task's steps, by parent: built once a frame, not once a task.
type Steps<'a> = BTreeMap<TaskId, Vec<&'a Task>>;

fn steps_by_parent(data: &Data) -> Steps<'_> {
    let mut steps = Steps::new();
    for s in data.tasks.values() {
        if let Some(parent) = s.parent_id {
            steps.entry(parent).or_default().push(s);
        }
    }
    steps
}

/// When `t` last moved, counting its steps and its agent's session, as the core's
/// `State::last_movement` does.
fn last_movement(t: &Task, steps: &Steps, data: &Data) -> UtcMs {
    let steps = steps.get(&t.id).map_or(&[][..], Vec::as_slice);
    stalled::last_movement(t, steps, |id| {
        data.sessions.get(&id).and_then(|r| r.session.last_seen_at)
    })
}

/// One project's share of the picture.
#[derive(Default)]
struct Share<'a> {
    tasks: Vec<&'a Task>,
    waiting: Vec<&'a SessionRow>,
}

/// How stuck a project's most stuck task is: the most days stalled, then a task on you
/// before an agent's, then the best priority. Less is more stuck.
type Stuck = (Reverse<i64>, Kind, u8);

impl Share<'_> {
    /// Its most stuck open task's [`Stuck`], if any is stalled.
    fn stuck(&self, steps: &Steps, data: &Data, now: &Now) -> Option<Stuck> {
        self.tasks
            .iter()
            .filter_map(|t| {
                let days = stalled_days(t, last_movement(t, steps, data), now)?;
                Some((Reverse(days), kind(t), prio(t)))
            })
            .min()
    }

    /// Whether a session linked to one of its tasks is working, wherever that session is
    /// filed.
    fn working(&self, data: &Data) -> bool {
        self.tasks.iter().any(|t| {
            t.session_id
                .and_then(|id| data.sessions.get(&id))
                .is_some_and(|s| s.display_state == DisplayState::Working)
        })
    }

    /// Needs you first, then the best priority, then a task on you, then the earliest due date.
    fn rank(&self) -> (bool, u8, bool, Date) {
        let mine = self.tasks.iter().any(|t| kind(t) == Kind::You);
        (
            self.waiting.is_empty(),
            self.tasks.iter().map(|t| prio(t)).min().unwrap_or(2),
            !mine,
            due_key(self.tasks.iter().filter_map(|t| t.due).min()),
        )
    }

    fn count(&self, k: Kind) -> usize {
        self.tasks.iter().filter(|t| kind(t) == k).count()
    }
}

/// The local date of `at` in `tz`.
fn local_day(at: UtcMs, tz: &TimeZone) -> Option<Date> {
    let ts = jiff::Timestamp::from_millisecond(at.0).ok()?;
    Some(tz.to_datetime(ts).date())
}

/// The plan's lines, none wider than `width` cells: the groups in `ui.plan_open` opened.
pub fn build(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Vec<Line> {
    let width = usize::from(width);
    let midnight = start_of_next_day(ctx.today, &ctx.tz);
    let mut lines = vec![header(data, ctx, width, midnight)];

    // By project id, `Group::None` for no project. A paused project's tasks aren't shown;
    // a session of it waiting on you is, since right now beats stale.
    let mut by: BTreeMap<Group, Share> = BTreeMap::new();
    for t in data.tasks.values().filter(|t| is_open(t)) {
        let group = group_by_id(t.project_id, data);
        if !paused(group, data) {
            by.entry(group).or_default().tasks.push(t);
        }
    }
    let waiting = data
        .sessions
        .values()
        .filter(|r| r.display_state == DisplayState::Waiting);
    for row in waiting {
        // By its project's id, as tasks are, so the two meet in one row.
        by.entry(session_group(row, data))
            .or_default()
            .waiting
            .push(row);
    }
    // The groups with a session working: by project, as the waiting ones are.
    let working: BTreeSet<Group> = data
        .sessions
        .values()
        .filter(|r| r.display_state == DisplayState::Working)
        .map(|r| session_group(r, data))
        .collect();

    if by.is_empty() {
        lines.push(Line::plain(
            cut(
                "  nothing tracked yet: moa fills this in as sessions report",
                width,
            ),
            Tone::Dim,
        ));
    } else {
        lines.push(Line::new(Vec::new()));
    }
    let now = Now::at(ctx.now, Duration::ZERO, ctx.tz.clone());
    let cx = Cx {
        data,
        ctx,
        width,
        midnight,
    };
    // Needs you first (`rank` leads with it), then the most stuck, the projects with nothing
    // stalled after every one with something; then today's order, then the name.
    let steps = steps_by_parent(data);
    let mut order: Vec<(Group, &Share, Option<Stuck>)> = by
        .iter()
        .map(|(group, g)| (*group, g, g.stuck(&steps, data, &now)))
        .collect();
    order.sort_by_cached_key(|(group, g, stuck)| {
        (
            g.waiting.is_empty(),
            stuck.is_none(),
            *stuck,
            g.rank(),
            cx.name(*group),
            *group,
        )
    });
    for (group, g, stuck) in order {
        let open = ui.plan_open.contains(&group);
        let stalled = stuck.map(|(Reverse(days), _, _)| days);
        let spin = working.contains(&group) || g.working(data);
        lines.push(cx.project_row(group, g, open, stalled, spin));
        if open {
            cx.rows(g, &mut lines);
        }
    }

    let quiet = quiet_projects(data, ctx, &by);
    if !quiet.is_empty() {
        lines.push(Line::new(Vec::new()));
        let text = format!("no open tasks: {}", quiet.join(", "));
        for line in text::wrap(&text, width.saturating_sub(1).max(10)) {
            // Which projects were active in the last 7 days changes with the day.
            let mut line = Line::plain(cut(&line, width), Tone::Dim);
            line.changes_at = Some(midnight);
            lines.push(line);
        }
    }
    lines
}

/// `Fri 13 Nov`, and how many tasks were done today (by the local day). It changes at
/// midnight.
fn header(data: &Data, ctx: &Ctx, width: usize, midnight: UtcMs) -> Line {
    let done = data
        .tasks
        .values()
        .filter(|t| t.status == TaskStatus::Done)
        .filter(|t| t.done_at.and_then(|at| local_day(at, &ctx.tz)) == Some(ctx.today))
        .count();
    let mut head = ctx.today.strftime("%a %d %b").to_string();
    if done > 0 {
        head.push_str(&format!(" · ✓ {done} done today"));
    }
    let mut line = Line::new(vec![Span::bold(cut(&head, width), Tone::Head)]);
    line.changes_at = Some(midnight);
    line
}

/// `<count> <what>`, the zero counts left out, joined by ` · `: on you (a waiting session
/// counts), the agents', and the waits.
fn counts(g: &Share) -> (String, usize) {
    let on_you = g.count(Kind::You) + g.waiting.len();
    let agents = g.count(Kind::Agent);
    let counts: Vec<String> = [
        (on_you, "on you"),
        (agents, if agents == 1 { "agent" } else { "agents" }),
        (g.count(Kind::Wait), "waiting"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    (counts.join(" · "), on_you)
}

/// How a project row fits its width: its name and counts (cut, if they had to be), the
/// spaces that pad the name's column, whether the stall shows, and the spaces before the
/// hint, if it shows.
#[derive(PartialEq, Eq, Debug)]
struct Fit {
    name: String,
    counts: String,
    pad: usize,
    stall: bool,
    hint_gap: Option<usize>,
}

/// `<mark> <name>[ <spin>] <counts>[ · <stall>]  <hint>` in `width` cells: the hint goes
/// first, then the stall, then the name is cut with `…`, never below 4 cells, and last the
/// counts' tail. The name's column is padded to [`NAME_COL`] when there's room, and the
/// hint ends at the right edge.
fn fit_row(
    width: usize,
    name: &str,
    spin_w: usize,
    counts: &str,
    stall: Option<&str>,
    hint: Option<&str>,
) -> Fit {
    let name_w = text::width(name) + spin_w;
    let base = 2 + name_w + 1 + text::width(counts);
    let stall_w = stall.map_or(0, |s| 3 + text::width(s));
    let hint_w = hint.map_or(0, |h| 2 + text::width(h));
    let levels = [(true, true), (true, false), (false, false)];
    for (with_stall, with_hint) in levels {
        let with_stall = with_stall && stall.is_some();
        let with_hint = with_hint && hint.is_some();
        let need = base + if with_stall { stall_w } else { 0 } + if with_hint { hint_w } else { 0 };
        if need <= width {
            let slack = width - need;
            let pad = NAME_COL.saturating_sub(name_w).min(slack);
            return Fit {
                name: name.to_string(),
                counts: counts.to_string(),
                pad,
                stall: with_stall,
                hint_gap: with_hint.then_some(2 + slack - pad),
            };
        }
    }
    let keep = text::width(name).min(4);
    let room = width.saturating_sub(2 + spin_w + 1 + text::width(counts));
    let name = text::ellipsize(name, room.max(keep));
    let counts_room = width.saturating_sub(2 + text::width(&name) + spin_w + 1);
    Fit {
        counts: shorten(counts, counts_room),
        name,
        pad: 0,
        stall: false,
        hint_gap: None,
    }
}

/// `counts` in `w` cells: cut, the spaces and `·` the cut left at its end dropped, then `…`.
fn shorten(counts: &str, w: usize) -> String {
    if text::width(counts) <= w {
        return counts.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let cut = text::cut(counts, w - 1);
    format!("{}…", cut.trim_end_matches([' ', '·']))
}

/// The projects active in the last 7 days with nothing open, and not listed above; the most
/// recent first. A project with an open task is in `by`, so `by` rules it out; a paused one
/// isn't shown.
fn quiet_projects(data: &Data, ctx: &Ctx, by: &BTreeMap<Group, Share>) -> Vec<String> {
    let mut quiet: Vec<(Date, String)> = data
        .projects
        .values()
        .filter(|p| p.status != ProjectStatus::Paused)
        .filter(|p| !by.contains_key(&Group::Project(p.id)))
        .filter_map(|p| Some((p.last_activity_on?, clean(&p.name))))
        .filter(|(d, _)| days_left(*d, ctx.today) >= -7)
        .collect();
    quiet.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    quiet.into_iter().map(|(_, name)| name).collect()
}

/// A due date as its own column: overdue and today stand out, the rest fade with distance.
fn due_chip(due: Date, today: Date) -> Span {
    let words = when(due, today);
    match days_left(due, today) {
        d if d < 0 => Span::bold(format!(" {words} "), Tone::Late),
        0 => Span::bold(format!(" {words} "), Tone::Today),
        d if d < 7 => Span::new(words, Tone::Soon),
        _ => Span::new(words, Tone::Dim),
    }
}

/// What every row is built against.
struct Cx<'c> {
    data: &'c Data,
    ctx: &'c Ctx,
    width: usize,
    midnight: UtcMs,
}

/// A row's look: its mark, title, tail and tone.
struct Row {
    mark: String,
    title: String,
    tail: String,
    tone: Tone,
    bold: bool,
}

impl Cx<'_> {
    /// The name a group's row shows.
    fn name(&self, group: Group) -> String {
        match group {
            Group::Project(id) => self
                .data
                .projects
                .get(&id)
                .map_or_else(|| NO_PROJECT.to_string(), |p| clean(&p.name)),
            Group::None => NO_PROJECT.to_string(),
        }
    }

    /// A group's one row (see [`fit_row`]): `▸`, `▾` when opened, or the blinking waiting
    /// mark when a session waits on you, which makes the row bold in the warn tone; else a
    /// group's colour when something is on you, else a heading's.
    fn project_row(
        &self,
        group: Group,
        g: &Share,
        open: bool,
        stalled: Option<i64>,
        working: bool,
    ) -> Line {
        let name = self.name(group);
        let hint = match group {
            Group::Project(id) => self.data.projects.get(&id).and_then(|p| p.hint.as_deref()),
            Group::None => None,
        };
        let hint = hint.map(clean).filter(|h| !h.trim().is_empty());
        let needs_you = !g.waiting.is_empty();
        let mark = match (needs_you, open) {
            (true, _) => state_glyph(DisplayState::Waiting, self.ctx.tick),
            (false, true) => "▾",
            (false, false) => "▸",
        };
        let spin = working.then(|| spinner(self.ctx.tick));
        let spin_w = spin.map_or(0, |s| 1 + text::width(s));
        let (counts, on_you) = counts(g);
        let stall = stalled.map(|d| format!("{d}d stalled"));
        let fit = fit_row(
            self.width,
            &name,
            spin_w,
            &counts,
            stall.as_deref(),
            hint.as_deref(),
        );
        let tone = match (needs_you, on_you > 0) {
            (true, _) => Tone::Warn,
            (false, true) => Tone::Group,
            (false, false) => Tone::Head,
        };
        let mut rest = format!("{} {}", " ".repeat(fit.pad), fit.counts);
        if let (true, Some(stall)) = (fit.stall, &stall) {
            rest.push_str(&format!(" · {stall}"));
        }
        let head = format!("{mark} {}", fit.name);
        let mut spans = match spin {
            Some(spin) => vec![
                Span::bold(head, tone),
                Span::new(format!(" {spin}"), Tone::Ok),
                Span::bold(rest, tone),
            ],
            None => vec![Span::bold(head + &rest, tone)],
        };
        if let (Some(gap), Some(hint)) = (fit.hint_gap, hint) {
            spans.push(Span::new(format!("{}{hint}", " ".repeat(gap)), Tone::Dim));
        }
        let mut line = Line::new(text::cut_spans(spans, self.width)).with_item(group.item());
        line.animated = needs_you || spin.is_some();
        // A stall's day count changes at local midnight.
        line.changes_at = Some(self.midnight);
        line
    }

    /// An opened group's rows: its waiting sessions, then its tasks in today's order, each
    /// step under its parent. A step whose parent isn't among them (an idea, done, in
    /// another project) is a row of its own; nothing is left out.
    fn rows(&self, g: &Share, out: &mut Vec<Line>) {
        let mut waiting = g.waiting.clone();
        waiting.sort_by_key(|r| r.session.id);
        for row in waiting {
            self.waiting(row, out);
        }
        let mut tasks = g.tasks.clone();
        tasks.sort_by_key(|t| (kind(t), prio(t), due_key(t.due), t.id));
        let ids: BTreeSet<TaskId> = tasks.iter().map(|t| t.id).collect();
        let step_of = |t: &Task| t.parent_id.filter(|p| *p != t.id && ids.contains(p));
        let mut shown = BTreeSet::new();
        for t in tasks.iter().filter(|t| step_of(t).is_none()) {
            self.task(t, 0, out);
            shown.insert(t.id);
            for step in tasks.iter().filter(|s| step_of(s) == Some(t.id)) {
                self.task(step, 2, out);
                shown.insert(step.id);
            }
        }
        // A step under a step, or a loop of them.
        for t in tasks.iter().filter(|t| !shown.contains(&t.id)) {
            self.task(t, 0, out);
        }
    }

    /// `<title or project>: the session needs you`, blinking.
    fn waiting(&self, row: &SessionRow, out: &mut Vec<Line>) {
        let title = row.session.title.as_deref().filter(|t| !t.is_empty());
        let name = title
            .or(row.project.as_deref())
            .unwrap_or(row.handle.as_str());
        let look = Row {
            mark: state_glyph(DisplayState::Waiting, self.ctx.tick).to_string(),
            title: format!("{}: the session needs you", clean(name)),
            tail: String::new(),
            tone: Tone::Warn,
            bold: true,
        };
        let first = out.len();
        self.item(look, None, Item::Session(row.session.id), 0, out);
        out[first].animated = true;
    }

    /// A task, `indent` more cells in: its priority leads the title, P0 in red whoever's move
    /// it is.
    fn task(&self, t: &Task, indent: usize, out: &mut Vec<Line>) {
        let title = clean(&t.title);
        let title = match t.priority {
            Some(Priority::P0) => format!("P0 {title}"),
            Some(Priority::P1) => format!("P1 {title}"),
            _ => title,
        };
        let red = t.priority == Some(Priority::P0);
        let (mark, tail, tone, animated) = match kind(t) {
            Kind::Wait => {
                let on = t.blocked_on.as_deref().filter(|b| !b.is_empty()).map(clean);
                let other = (t.who == Some(Who::Other)).then(|| "someone else".to_string());
                let tail = on.or(other).unwrap_or_default();
                ("◷".to_string(), tail, Tone::Dim, false)
            }
            Kind::Agent => {
                let working = t
                    .session_id
                    .and_then(|id| self.data.sessions.get(&id))
                    .is_some_and(|s| s.display_state == DisplayState::Working);
                if working {
                    let mark = spinner(self.ctx.tick).to_string();
                    (mark, "agent working".to_string(), Tone::Ok, true)
                } else {
                    ("◐".to_string(), "agent".to_string(), Tone::Ok, false)
                }
            }
            Kind::You => {
                // `▸` and `▾` are the project rows'.
                let mark = if t.today == Some(self.ctx.today) {
                    "★"
                } else {
                    "•"
                };
                (mark.to_string(), String::new(), Tone::Text, false)
            }
        };
        let look = Row {
            mark,
            title,
            tail,
            tone: if red { Tone::P0 } else { tone },
            bold: red,
        };
        let first = out.len();
        self.item(look, t.due, Item::Task(t.id), indent, out);
        out[first].animated = animated;
        // The due chip and the ★ follow the local day.
        if t.due.is_some() || t.today.is_some() {
            out[first].changes_at = Some(self.midnight);
        }
    }

    /// A row, `indent` more cells in, that wraps under its mark, only its first line
    /// selectable, its due date on the right. Too narrow for a date column, the date joins
    /// the tail, and overdue or today still stands out.
    fn item(
        &self,
        mut look: Row,
        due: Option<Date>,
        item: Item,
        indent: usize,
        out: &mut Vec<Line>,
    ) {
        let mut chip = due.map(|d| due_chip(d, self.ctx.today));
        if let Some(c) = &chip
            && self.width.saturating_sub(6 + text::width(&c.text)) < 16
        {
            if matches!(c.tone, Tone::Late | Tone::Today) {
                look.tone = Tone::Warn;
                look.bold = false;
            }
            let date = c.text.trim();
            look.tail = [look.tail.as_str(), date]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            chip = None;
        }
        let text = if look.tail.is_empty() {
            look.title
        } else {
            format!("{}  ({})", look.title, look.tail)
        };
        let chip_w = chip.as_ref().map_or(0, |c| text::width(&c.text) + 1);
        let wrap_w = self.width.saturating_sub(5 + indent + chip_w).max(10);
        let span = |s: String| Span::styled(cut(&s, self.width), look.tone, look.bold);
        let mut wrapped = text::wrap(&text, wrap_w).into_iter();
        let first = wrapped.next().unwrap_or_default();
        let lead = " ".repeat(2 + indent);
        let mut line =
            Line::new(vec![span(format!("{lead}{} {first}", look.mark))]).with_item(item);
        line.chip = chip;
        out.push(line);
        for rest in wrapped {
            out.push(Line::wrapped(vec![span(format!("{lead}  {rest}"))]));
        }
    }
}
