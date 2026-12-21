//! A `Change` is one edit to one row. The store turns it into SQL and the state applies it in
//! memory, so both stay in step.

use crate::layout::CURRENT_KEY;
use crate::model::{
    ActivityRow, Ask, Conversation, DayPlan, Event, FeedEntry, Group, MoaThread, Nag, Note,
    PaneBinding, Project, Report, Session, SessionId, SpikePane, Suggestion, Task, TaskEvent,
    TaskId, Terminal, Workspace,
};
use crate::publish::{BAR_KEY_PREFIX, MOA_KEY_PREFIX, Topic};

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Project(Project),
    Task(Task),
    Note(Note),
    Suggestion(Suggestion),
    Session(Session),
    Conversation(Conversation),
    PaneBinding(PaneBinding),
    SpikePane(SpikePane),
    Event(Event),
    Activity(ActivityRow),
    Group(Group),
    Ask(Ask),
    Thread(MoaThread),
    Feed(FeedEntry),
    Nag(Nag),
    Report(Report),
    Terminal(Terminal),
    Workspace(Workspace),
    DayPlan(DayPlan),
    /// A `task_history` row: append-only, like events.
    TaskEvent(TaskEvent),
    /// Replaces the whole set of tasks `task_id` blocks; an empty list clears it.
    Blocks {
        task_id: TaskId,
        blocks: Vec<TaskId>,
    },
    /// `None` deletes the key.
    Meta {
        key: String,
        value: Option<String>,
    },
    DeletePaneBinding(SessionId),
    DeleteSpikePane(SessionId),
    DeleteGroup(String),
    /// A report's id: it was carried to moa's agent.
    DeleteReport(i64),
}

/// The key of a `conversations` row: `<agent_kind>/<conversation_id>`. The store names rows it
/// can't load with this too, so a skipped row and a later write share one spelling.
pub fn conversation_key(agent_kind: impl std::fmt::Display, conversation_id: &str) -> String {
    format!("{agent_kind}/{conversation_id}")
}

/// The key of a `nags` row: `#<task_id>/<due>/<day>`.
pub fn nag_key(
    task_id: impl std::fmt::Display,
    due: impl std::fmt::Display,
    day: impl std::fmt::Display,
) -> String {
    format!("#{task_id}/{due}/{day}")
}

impl Change {
    /// The topics this change can alter.
    pub fn topics(&self) -> &'static [Topic] {
        match self {
            Change::Session(_) => &[Topic::Sessions, Topic::Status],
            // A session row names its conversation, and an index row the session that holds
            // it.
            Change::Conversation(_) => &[Topic::Sessions, Topic::Conversations],
            // A session row says whether its binding is adopted.
            Change::PaneBinding(_) | Change::DeletePaneBinding(_) => &[Topic::Sessions],
            Change::Project(_) => &[Topic::Projects, Topic::Sessions],
            Change::Activity(_) => &[Topic::Activity],
            Change::Task(_) => &[Topic::Tasks],
            Change::Suggestion(_) => &[Topic::Suggestions],
            Change::Ask(_) => &[Topic::Asks],
            Change::Group(_) | Change::DeleteGroup(_) => &[Topic::Groups],
            Change::Terminal(_) => &[Topic::Terms],
            Change::DayPlan(_) => &[Topic::Day],
            // A thread change moves the `state` row's thread.
            Change::Thread(_) | Change::Feed(_) => &[Topic::Feed],
            // The `state` row counts the reports waiting.
            Change::Report(_) | Change::DeleteReport(_) => &[Topic::Feed],
            // No view shows a task's coaching history, what it blocks, or the worktrees moa
            // created.
            Change::Event(_)
            | Change::Note(_)
            | Change::SpikePane(_)
            | Change::Nag(_)
            | Change::TaskEvent(_)
            | Change::Blocks { .. }
            | Change::Workspace(_)
            | Change::DeleteSpikePane(_) => &[],
            // The views read two meta values: the current layout, and the folds.
            Change::Meta { key, .. } if key == CURRENT_KEY => &[Topic::Layouts],
            // The console's bar is a row of the feed topic, and moa's own keys (`/auto`'s,
            // `/account`'s) go with its `state` row.
            Change::Meta { key, .. }
                if key.starts_with(BAR_KEY_PREFIX) || key.starts_with(MOA_KEY_PREFIX) =>
            {
                &[Topic::Feed]
            }
            Change::Meta { .. } => &[Topic::Brain],
        }
    }

    /// `(table, key)` of the row this edits. `.0` is always the SQL table name. Keys: `#<id>` for
    /// integer ids; the moa id for sessions and their panes; the path for groups; the thread id
    /// for `moa_threads`; `<agent_kind>/<conversation_id>` for conversations (the table's primary
    /// key, kind as its SQL text); `#<task_id>/<due>/<day>` for nags; the day for a day plan;
    /// `#<task_id>` for a task's whole `task_blocks` set. `None` for `Meta`.
    pub fn row(&self) -> Option<(&'static str, String)> {
        Some(match self {
            Change::Project(r) => ("projects", format!("#{}", r.id)),
            Change::Task(r) => ("tasks", format!("#{}", r.id)),
            Change::Note(r) => ("notes", format!("#{}", r.id)),
            Change::Suggestion(r) => ("suggestions", crate::state::suggestion_key(r.id)),
            Change::Session(r) => ("sessions", r.id.to_string()),
            Change::Conversation(r) => (
                "conversations",
                conversation_key(r.agent_kind, &r.conversation_id),
            ),
            Change::PaneBinding(r) => ("pane_bindings", r.session_id.to_string()),
            Change::SpikePane(r) => ("spike_panes", r.session_id.to_string()),
            Change::Event(r) => ("events", format!("#{}", r.id)),
            Change::Activity(r) => ("activity", format!("#{}", r.id)),
            Change::Group(r) => ("groups", r.path.clone()),
            Change::Ask(r) => ("asks", format!("#{}", r.id)),
            Change::Thread(r) => ("moa_threads", r.thread_id.clone()),
            Change::Feed(r) => ("feed", format!("#{}", r.id)),
            Change::Nag(r) => ("nags", nag_key(r.task_id, r.due, r.day)),
            Change::Report(r) => ("reports", format!("#{}", r.id)),
            Change::Terminal(r) => ("terminals", format!("#{}", r.id)),
            Change::Workspace(r) => ("workspaces", format!("#{}", r.id)),
            Change::DayPlan(r) => ("day_plans", r.day.to_string()),
            Change::TaskEvent(r) => ("task_history", format!("#{}", r.id)),
            Change::Blocks { task_id, .. } => ("task_blocks", format!("#{task_id}")),
            Change::Meta { .. } => return None,
            Change::DeletePaneBinding(id) => ("pane_bindings", id.to_string()),
            Change::DeleteSpikePane(id) => ("spike_panes", id.to_string()),
            Change::DeleteGroup(path) => ("groups", path.clone()),
            Change::DeleteReport(id) => ("reports", format!("#{id}")),
        })
    }
}
