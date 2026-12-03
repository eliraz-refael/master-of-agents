//! The look block (the coach's spec, section 3): the open tasks that stalled or whose look
//! day came, and the active projects whose look day came, with the facts moa needs to coach
//! each. Every prompt but an ask's carries it ([`super::prompt`]), and its commit records each
//! item told: a `shown` row for a task (its open cards closed as `ignored`), the project in
//! [`LOOKED_KEY`]. At most [`LOOK_MAX`] items a prompt and [`LOOK_DAILY`] a local day, each
//! once a day, read from saved rows so a restart repeats none. They never go on their own
//! (U18).

use std::cmp::Reverse;
use std::collections::BTreeSet;

use jiff::civil::Date;

use super::reports::heading_field;
use crate::Now;
use crate::change::Change;
use crate::core::Tx;
use crate::model::{
    HistoryKind, Priority, Project, ProjectId, ProjectStatus, Task, TaskId, TaskStatus, Who,
};
use crate::ops::suggestions::close_open_cards;
use crate::ops::tasks::history_row;
use crate::stalled::stalled_days;
use crate::state::State;
use crate::time::local_day;

/// The most items one prompt carries.
pub const LOOK_MAX: usize = 3;
/// The most items told in one local day.
pub const LOOK_DAILY: usize = 3;
/// The `meta` key of the projects told today: `YYYY-MM-DD` and their comma-separated ids.
pub const LOOKED_KEY: &str = "moa.looked";
/// The look block's first line.
pub const HEADING: &str = "Look again (see \"Help the user start\"; set each one's next look):";
/// How many history rows a task's item carries.
const HISTORY_ROWS: usize = 5;

/// The items one prompt tells: tasks first, then projects, each in its order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looked {
    pub tasks: Vec<TaskId>,
    pub projects: Vec<ProjectId>,
}

impl Looked {
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty() && self.projects.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tasks.len() + self.projects.len()
    }
}

/// The items a prompt now carries: those due a look and untold today, tasks first (the most
/// stuck first), then projects (the oldest look first); as many as the prompt and the day
/// have room for.
pub fn look_now(state: &State, now: &Now) -> Looked {
    let shown = shown_today(state, now);
    let looked = looked_today(state, now);
    let room = LOOK_MAX.min(LOOK_DAILY.saturating_sub(shown.len() + looked.len()));
    let mut tasks: Vec<(Reverse<i64>, u8, u8, TaskId)> = state
        .tasks()
        .filter(|t| !shown.contains(&t.id) && task_due(state, now, t))
        .map(|t| {
            let days = days_since_move(state, now, t).unwrap_or(-1);
            (Reverse(days), who_rank(t.who), priority_rank(t), t.id)
        })
        .collect();
    tasks.sort();
    let mut projects: Vec<(Date, ProjectId)> = state
        .projects()
        .filter(|p| !looked.contains(&p.id) && p.status == ProjectStatus::Active)
        .filter_map(|p| p.look_at.filter(|d| *d <= now.local_day).map(|d| (d, p.id)))
        .collect();
    projects.sort();
    let tasks: Vec<TaskId> = tasks.into_iter().map(|t| t.3).take(room).collect();
    let left = room - tasks.len();
    let projects = projects.into_iter().map(|p| p.1).take(left).collect();
    Looked { tasks, projects }
}

/// Whether task `t` is due a look: open, `todo` or `active`, not a step, in no project or an
/// active one; and its look day came, or it has none and it stalled.
fn task_due(state: &State, now: &Now, t: &Task) -> bool {
    let status = matches!(t.status, TaskStatus::Todo | TaskStatus::Active);
    let project = t.project_id.is_none_or(|id| {
        state
            .projects
            .get(&id)
            .is_some_and(|p| p.status == ProjectStatus::Active)
    });
    if !status || t.parent_id.is_some() || !project {
        return false;
    }
    match t.look_at {
        Some(d) => d <= now.local_day,
        None => stalled_days(t, state.last_movement(t), now).is_some(),
    }
}

/// The local days since task `t` last moved; `None` while that is unknown (`moved_at` 0).
fn days_since_move(state: &State, now: &Now, t: &Task) -> Option<i64> {
    if t.moved_at.0 == 0 {
        return None;
    }
    let moved = local_day(state.last_movement(t), &now.tz);
    Some(i64::from(moved.until(now.local_day).ok()?.get_days()))
}

/// On you, then an agent's, then no one's, then someone else's.
fn who_rank(who: Option<Who>) -> u8 {
    match who {
        Some(Who::You) => 0,
        Some(Who::Agent) => 1,
        None => 2,
        Some(Who::Other) => 3,
    }
}

/// The best priority first; none last.
fn priority_rank(t: &Task) -> u8 {
    t.priority
        .and_then(|p| Priority::ALL.iter().position(|q| *q == p))
        .map_or(u8::MAX, |i| i as u8)
}

/// The tasks with a `shown` row on `now`'s local day: told in a look today, they stay out of
/// today's due block too ([`super::due::due_except`]).
pub(crate) fn shown_today(state: &State, now: &Now) -> BTreeSet<TaskId> {
    state
        .history()
        .filter(|e| e.kind == HistoryKind::Shown && local_day(e.at, &now.tz) == now.local_day)
        .map(|e| e.task_id)
        .collect()
}

/// The projects [`LOOKED_KEY`] says were told on `now`'s local day; none for another day's.
fn looked_today(state: &State, now: &Now) -> Vec<ProjectId> {
    let Some((day, ids)) = state.meta(LOOKED_KEY).and_then(|v| v.split_once(' ')) else {
        return Vec::new();
    };
    if day != now.local_day.to_string() {
        return Vec::new();
    }
    ids.split(',')
        .filter_map(|id| id.trim().parse().ok().map(ProjectId))
        .collect()
}

/// The look block of `looked`: its heading, then a line for each item (a task's open steps
/// and newest history rows under it). Titles are one line of at most 80 characters.
pub fn block(state: &State, now: &Now, looked: &Looked) -> String {
    let mut lines = vec![HEADING.to_string()];
    for t in looked.tasks.iter().filter_map(|id| state.tasks.get(id)) {
        lines.push(task_line(state, now, t));
        let steps: Vec<String> = state
            .steps_of(t.id)
            .into_iter()
            .filter(|s| s.status.is_open())
            .map(|s| format!("#{} {} ({})", s.id, quoted(&s.title), s.status))
            .collect();
        if !steps.is_empty() {
            lines.push(format!("  steps: {}", steps.join(", ")));
        }
        let mut history = state.history_of(t.id, HISTORY_ROWS);
        history.reverse();
        let history: Vec<String> = history
            .into_iter()
            .map(|e| {
                let day = short(local_day(e.at, &now.tz));
                match &e.detail {
                    Some(d) => format!("{day} {} {}", e.kind, heading_field(d)),
                    None => format!("{day} {}", e.kind),
                }
            })
            .collect();
        if !history.is_empty() {
            lines.push(format!("  history: {}", history.join("; ")));
        }
    }
    for p in looked
        .projects
        .iter()
        .filter_map(|id| state.projects.get(id))
    {
        lines.push(project_line(state, p));
    }
    lines.join("\n")
}

/// `- task #ID "title" · project · who · look · age · due · blocks`, a part with nothing to
/// show left out.
fn task_line(state: &State, now: &Now, t: &Task) -> String {
    let mut parts = vec![format!("- task #{} {}", t.id, quoted(&t.title))];
    let project = t.project_id.and_then(|id| state.projects.get(&id));
    parts.extend(project.map(|p| heading_field(&p.name)));
    parts.extend(who_text(t.who).map(str::to_string));
    let stalled = stalled_days(t, state.last_movement(t), now);
    match t.look_at {
        Some(d) => {
            parts.push(format!("look was {}", short(d)));
            parts.extend(match stalled {
                Some(n) => Some(format!("stalled {n}d")),
                None => days_since_move(state, now, t).map(|n| format!("moved {n}d ago")),
            });
        }
        None => parts.extend(stalled.map(|n| format!("stalled {n}d"))),
    }
    parts.extend(t.due.map(|d| format!("due {}", short(d))));
    // Only the open tasks it blocks: a `task_blocks` row outlives the task it names.
    let blocks: Vec<String> = state
        .blocks_of(t.id)
        .iter()
        .filter_map(|id| state.tasks.get(id))
        .filter(|b| b.status.is_open())
        .map(|b| format!("#{} {}", b.id, quoted(&b.title)))
        .collect();
    if !blocks.is_empty() {
        parts.push(format!("blocks {}", blocks.join(", ")));
    }
    let put_off = put_offs(state, t.id);
    if put_off > 0 {
        parts.push(format!("put off {put_off}× in a row"));
    }
    parts.join(" · ")
}

/// How many times in a row task `id` was put off, newest first: each moment (its rows at one
/// `at`) with a `not_now`, `ignored` or `skipped` counts once, and one with a `chose`,
/// `handed` or `broke_down` and none of those ends the run. moa's rhythm and skip guard read
/// it, since the newest [`HISTORY_ROWS`] rows hold less than 3 put-offs.
fn put_offs(state: &State, id: TaskId) -> usize {
    let rows = state.history_of(id, usize::MAX);
    let mut moments: Vec<Vec<HistoryKind>> = Vec::new();
    let mut last_at = None;
    for e in rows {
        match moments.last_mut() {
            Some(kinds) if last_at == Some(e.at) => kinds.push(e.kind),
            _ => moments.push(vec![e.kind]),
        }
        last_at = Some(e.at);
    }
    let off = |k: &HistoryKind| {
        matches!(
            k,
            HistoryKind::NotNow | HistoryKind::Ignored | HistoryKind::Skipped
        )
    };
    let moved = |k: &HistoryKind| {
        matches!(
            k,
            HistoryKind::Chose | HistoryKind::Handed | HistoryKind::BrokeDown
        )
    };
    let mut n = 0;
    for kinds in moments {
        if kinds.iter().any(off) {
            n += 1;
        } else if kinds.iter().any(moved) {
            break;
        }
    }
    n
}

/// `- project NAME · look · counts · hint`: its open tasks (not steps) on you and an agent's,
/// a count of 0 left out.
fn project_line(state: &State, p: &Project) -> String {
    let mut parts = vec![format!("- project {}", heading_field(&p.name))];
    parts.extend(p.look_at.map(|d| format!("look was {}", short(d))));
    let count = |who: Who| {
        state
            .tasks()
            .filter(|t| t.project_id == Some(p.id) && t.parent_id.is_none())
            .filter(|t| t.status.is_open() && t.who == Some(who))
            .count()
    };
    let counts: Vec<String> = [(Who::You, "on you"), (Who::Agent, "agent's")]
        .into_iter()
        .map(|(who, label)| (count(who), label))
        .filter(|(n, _)| *n > 0)
        .map(|(n, label)| format!("{n} {label}"))
        .collect();
    if !counts.is_empty() {
        parts.push(counts.join(", "));
    }
    parts.extend(p.hint.as_deref().map(|h| format!("hint {}", quoted(h))));
    parts.join(" · ")
}

/// `on you`, `an agent's`, `on someone else` or nothing: moa needs the last to tell a task
/// honestly waiting on someone else, which gets no card.
fn who_text(who: Option<Who>) -> Option<&'static str> {
    match who {
        Some(Who::You) => Some("on you"),
        Some(Who::Agent) => Some("an agent's"),
        Some(Who::Other) => Some("on someone else"),
        None => None,
    }
}

/// `text` as one line of at most 80 characters, in double quotes.
fn quoted(text: &str) -> String {
    format!("\"{}\"", heading_field(text))
}

/// `MM-DD`.
fn short(d: Date) -> String {
    format!("{:02}-{:02}", d.month(), d.day())
}

/// What the commit of the prompt that carries `looked` saves: for each task a `shown` row,
/// then its open cards closed as `ignored`; then, when it tells a project, [`LOOKED_KEY`]
/// with today's projects told and the new ones.
pub(crate) fn told(state: &State, tx: &mut Tx, now: &Now, looked: &Looked) -> Vec<Change> {
    let mut changes = Vec::new();
    for &task in &looked.tasks {
        changes.push(history_row(state, tx, now, task, HistoryKind::Shown, None));
        changes.extend(close_open_cards(state, tx, now, task).1);
    }
    if !looked.projects.is_empty() {
        let mut ids = looked_today(state, now);
        for p in &looked.projects {
            if !ids.contains(p) {
                ids.push(*p);
            }
        }
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        changes.push(Change::Meta {
            key: LOOKED_KEY.to_string(),
            value: Some(format!("{} {}", now.local_day, ids.join(","))),
        });
    }
    changes
}
