//! A world for moa's prompts and what they carry: the typical brain with tasks, open
//! terminals and a suggestion waiting for its yes, moa's account `acct-a`, the tmux link up,
//! and a session of it that reports.

use jiff::ToSpan;
use jiff::civil::Date;
use moa_core::UtcMs;
use moa_core::central::opening::BRIEFED_KEY;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, RefuseWrites, TmuxIn, handle_checked};
use moa_core::hook::HookKind;
use moa_core::model::{
    AgentKind, Choice, HistoryKind, Lifecycle, Location, Nag, OpenedBy, Priority, Project,
    ProjectId, ProjectStatus, Suggestion, SuggestionId, SuggestionStatus, Task, TaskBlock,
    TaskEvent, TaskId, TaskStatus, TermId, Terminal, Who,
};
use moa_core::op::{Answer, ConnId, Op, ReqId, TaskSet};
use moa_core::state::{CallerInfo, Deps, Snapshot, State};
use moa_core::tmux::notify::Notification;
use moa_testkit::brain::TypicalBrain;

use super::central::{end_turn, fire, play, toml};
use super::{at, generation, link_up};

pub const SEC: i64 = 1_000;
pub const MIN: i64 = 60 * SEC;
pub const HOUR: i64 = 60 * MIN;
pub const DAY: i64 = 24 * HOUR;

/// The due block of [`five_due`] on the typical brain's day (D10).
pub const DUE_BLOCK: &str = "Due by tomorrow (end your reply with these lines as they are):\n\
                         ⏰ 2 days overdue: Reply to Kite; Renew the domain\n\
                         ⏰ 1 day overdue: Send the invoice\n\
                         ⏰ Due today: Merge PR #3\n\
                         ⏰ Due tomorrow: Book the venue";

/// The suggestion each world has open, with nothing to run: a yes to it waits for moa.
pub const YES_ID: i64 = 900;

/// The typical brain with the tasks and open terminals given, open suggestion [`YES_ID`],
/// moa's account `acct-a` and `settings` after its `moa.toml`, and the tmux link up; a
/// session of it that reports.
pub struct World {
    pub b: TypicalBrain,
    pub st: State,
    /// What the start said.
    pub start: Vec<Effect>,
    pub session: (String, String),
    /// The open terminals it started with.
    pub terminals: Vec<Terminal>,
    pub seq: u32,
    pub req: u64,
}

impl World {
    /// `tasks` made on the brain's day, `terminals` against its home. moa opened the day
    /// already: nothing here briefs it again ([`World::build`] for one that does).
    pub fn new(
        tasks: impl FnOnce(Date) -> Vec<Task>,
        terminals: impl FnOnce(&TypicalBrain) -> Vec<Terminal>,
        settings: &str,
    ) -> World {
        let opened = |today: Date| vec![(BRIEFED_KEY, today.to_string())];
        World::build(tasks, terminals, settings, opened)
    }

    /// [`World::new`], its `meta` rows what `meta` says on the brain's day.
    pub fn build(
        tasks: impl FnOnce(Date) -> Vec<Task>,
        terminals: impl FnOnce(&TypicalBrain) -> Vec<Terminal>,
        settings: &str,
        meta: impl FnOnce(Date) -> Vec<(&'static str, String)>,
    ) -> World {
        let rows = |b: &TypicalBrain, snap: &mut Snapshot| {
            let today = b.now().local_day;
            snap.tasks = tasks(today);
            snap.meta = meta(today)
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
        };
        World::shaped(rows, terminals, settings)
    }

    /// The typical brain's snapshot as `rows` leaves it, then [`World::build`]'s terminals,
    /// open suggestion and settings.
    pub fn shaped(
        rows: impl FnOnce(&TypicalBrain, &mut Snapshot),
        terminals: impl FnOnce(&TypicalBrain) -> Vec<Terminal>,
        settings: &str,
    ) -> World {
        let b = TypicalBrain::new();
        let mut snap = b.snapshot();
        rows(&b, &mut snap);
        let terminals = terminals(&b);
        snap.next_ids.terminal = terminals.iter().map(|t| t.id.0 + 1).max().unwrap_or(1);
        snap.terminals = terminals.clone();
        snap.suggestions.push(Suggestion {
            id: SuggestionId(YES_ID),
            text: "Kite has 3 overdue tasks blocked on the domain; move them to Friday?".into(),
            status: SuggestionStatus::Open,
            actions: vec![],
            actions_raw: None,
            actions_invalid: None,
            result: None,
            created_at: UtcMs(1),
            resolved_at: None,
            task_id: None,
            choices: Vec::new(),
            chosen: None,
        });
        let deps = Deps {
            home: b.home.clone(),
            parse_action: Some(moa_proto::cli::parse_action),
            ..Deps::default()
        };
        let settings = format!("{}{settings}", toml("acct-a"));
        let (mut st, start) = super::started_at(&b, &settings, deps, snap, b.now());
        link_up(&b, &mut st);
        let session = st
            .sessions()
            .filter(|s| s.lifecycle == Lifecycle::Live && s.location == Location::Here)
            .filter(|s| s.archived_at.is_none())
            .find_map(|s| {
                let c = st
                    .conversations_of(s.id)
                    .find(|c| c.agent_kind == AgentKind::Claude)?;
                Some((s.id.to_string(), c.conversation_id.clone()))
            })
            .expect("a live session of the typical brain");
        World {
            b,
            st,
            start,
            session,
            terminals,
            seq: 0,
            req: 0,
        }
    }

    /// The typical brain's time, `ms` later.
    pub fn t(&self, ms: i64) -> i64 {
        self.b.now().wall.0 + ms
    }

    pub fn today(&self) -> Date {
        self.b.now().local_day
    }

    /// The session finishes a turn at `ms`.
    pub fn report(&mut self, ms: i64) -> Vec<Effect> {
        self.seq += 1;
        let kind = HookKind::TurnEnded {
            last_message: "Merged PR #3".into(),
        };
        let (id, conversation) = &self.session;
        let envelope = super::envelope(id, conversation, UtcMs(ms), self.seq, kind);
        let input = Input::Hook {
            reply: None,
            envelope,
        };
        handle_checked(&mut self.st, input, at(UtcMs(ms)))
    }

    /// A wake-up at `ms`: the turn under way ends, the session reports, and the `Wake`
    /// timer fires once the report settles; moa's agent starts and opens what it is asked.
    pub fn wake(&mut self, ms: i64) -> Vec<Effect> {
        if self.st.central().turn.is_some() {
            end_turn(&mut self.st, ms);
        }
        self.report(ms);
        let w = ms + 45 * SEC;
        let fx = fire(&mut self.st, w);
        play(&mut self.st, w, fx)
    }

    /// Your yes to [`YES_ID`] at `ms`; moa's agent starts and opens what it is asked.
    pub fn yes(&mut self, ms: i64) -> Vec<Effect> {
        let op = Op::SuggestionAnswer {
            id: Some(YES_ID),
            answer: Answer::Yes,
        };
        self.op_from(ms, CallerInfo::default(), op)
    }

    /// tmux says `text` to the daemon's control client at `ms` (a `moa:` mailbox line).
    pub fn message(&mut self, ms: i64, text: &str) -> Vec<Effect> {
        let t = TmuxIn::Notification(Notification::Message(text.into()));
        handle_checked(&mut self.st, Input::Tmux(t), at(UtcMs(ms)))
    }

    /// `op` at `ms` from `caller`; moa's agent starts and opens what it is asked.
    pub fn op_from(&mut self, ms: i64, caller: CallerInfo, op: Op) -> Vec<Effect> {
        self.req += 1;
        let input = Input::Client {
            conn: ConnId(1),
            req: ReqId(self.req),
            caller,
            op,
        };
        let fx = handle_checked(&mut self.st, input, at(UtcMs(ms)));
        play(&mut self.st, ms, fx)
    }

    /// Your prompt `text` at `ms`; moa's agent starts and opens what it is asked.
    pub fn prompt(&mut self, ms: i64, text: &str) -> Vec<Effect> {
        let op = Op::ConsolePrompt {
            text: text.into(),
            wait: false,
        };
        self.op_from(ms, CallerInfo::default(), op)
    }

    /// From `ms` until `until` the store refuses writes; the core reloads what it saved.
    pub fn refuse_writes(&mut self, ms: i64, until: i64) -> Vec<Effect> {
        let mut snapshot = Snapshot {
            tasks: self.st.tasks().cloned().collect(),
            reports: self.st.reports().cloned().collect(),
            threads: self.st.threads().cloned().collect(),
            terminals: self.terminals.clone(),
            ..self.b.snapshot()
        };
        let next = self.terminals.iter().map(|t| t.id.0 + 1).max().unwrap_or(1);
        snapshot.next_ids.terminal = next;
        let input = Input::Reload {
            snapshot: Box::new(snapshot),
            refuse_writes: Some(RefuseWrites {
                until: UtcMs(until),
                reason: "the disk is full".into(),
            }),
        };
        handle_checked(&mut self.st, input, at(UtcMs(ms)))
    }

    /// `task set ID --due DUE` at `ms`.
    pub fn set_due(&mut self, ms: i64, id: i64, due: Date) -> Vec<Effect> {
        self.req += 1;
        let op = Op::TaskSet(TaskSet {
            id,
            due: Some(due.to_string()),
            ..TaskSet::default()
        });
        let input = Input::Client {
            conn: ConnId(1),
            req: ReqId(self.req),
            caller: Default::default(),
            op,
        };
        handle_checked(&mut self.st, input, at(UtcMs(ms)))
    }
}

/// Task `id`, titled `title`, `status`, due `days` from `today` (none for `None`). Its last
/// move is unknown (`moved_at` 0), so it never stalls.
pub fn task(id: i64, title: &str, status: TaskStatus, today: Date, days: Option<i64>) -> Task {
    Task {
        id: TaskId(id),
        project_id: None,
        title: title.into(),
        status,
        blocked_on: None,
        today: None,
        session_id: None,
        note: None,
        who: None,
        due: days.map(|d| today.checked_add(d.days()).unwrap()),
        priority: None,
        created_at: UtcMs(1),
        updated_at: UtcMs(1),
        done_at: None,
        parent_id: None,
        moved_at: UtcMs(0),
        look_at: None,
    }
}

/// D10's tasks on `today`: two 2 days overdue, one 1 day overdue, one today and one
/// tomorrow; and one due in 2 days and one done, which aren't due by tomorrow.
pub fn five_due(today: Date) -> Vec<Task> {
    let todo = TaskStatus::Todo;
    vec![
        task(1, "Reply to Kite", todo, today, Some(-2)),
        task(2, "Renew the domain", TaskStatus::Active, today, Some(-2)),
        task(3, "Send the invoice", TaskStatus::Waiting, today, Some(-1)),
        task(4, "Merge PR #3", todo, today, Some(0)),
        task(5, "Book the venue", TaskStatus::Blocked, today, Some(1)),
        task(6, "Pack the booth", todo, today, Some(2)),
        task(7, "File the taxes", TaskStatus::Done, today, Some(-1)),
        task(8, "Plan Harbor", todo, today, None),
    ]
}

// ---------- stalled tasks and looks ----------

/// The look block of [`look_rows`] on the typical brain's day (Sunday 2026-11-15): its three
/// tasks, most stuck first; the project waits for the next prompt.
pub const LOOK_BLOCK: &str = "Look again (see \"Help the user start\"; set each one's next look):\n\
- task #12 \"Buy the domain\" · website · on you · stalled 17d · due 11-12 · blocks #13 \"Set up DNS\", #14 \"HTTPS\" · put off 1× in a row\n\
\x20 steps: #20 \"Compare registrars\" (todo)\n\
\x20 history: 11-01 shown; 11-01 carded #4; 11-03 not_now; 11-08 shown; 11-08 carded #5\n\
- task #31 \"Write the launch post\" · book · an agent's · look was 11-14 · stalled 10d\n\
- task #40 \"Sort the photos\" · stalled 8d";

/// Task `id`, titled `title`, `todo`, in no project, last moved `days` days before `now`.
pub fn moved(id: i64, title: &str, now: UtcMs, days: i64) -> Task {
    let at = UtcMs(now.0 - days * DAY);
    Task {
        created_at: at,
        updated_at: at,
        moved_at: at,
        ..task(id, title, TaskStatus::Todo, Date::MIN, None)
    }
}

/// Active project `id` named `name`, with no folder.
pub fn project(id: i64, name: &str) -> Project {
    Project {
        id: ProjectId(id),
        name: name.into(),
        path: None,
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: None,
        created_at: UtcMs(1),
        updated_at: UtcMs(1),
        look_at: None,
        hint: None,
    }
}

/// History row `id` of task `task`: `kind` at `at`, with `detail`.
pub fn event(id: i64, task: i64, at: UtcMs, kind: HistoryKind, detail: Option<&str>) -> TaskEvent {
    TaskEvent {
        id,
        task_id: TaskId(task),
        at,
        kind,
        detail: detail.map(str::to_string),
    }
}

/// Open card `id` coaching task `task`, with a choice.
pub fn card(id: i64, task: i64) -> Suggestion {
    Suggestion {
        id: SuggestionId(id),
        text: format!("Shall we start task #{task}?"),
        status: SuggestionStatus::Open,
        actions: vec![],
        actions_raw: None,
        actions_invalid: None,
        result: None,
        created_at: UtcMs(1),
        resolved_at: None,
        task_id: Some(TaskId(task)),
        choices: vec![Choice {
            label: "start it".into(),
            actions: vec![],
        }],
        chosen: None,
    }
}

/// `tasks` in place of the typical brain's, and none of its suggestions; the next ids past
/// the rows tests add.
pub fn with_tasks(snap: &mut Snapshot, tasks: Vec<Task>) {
    snap.tasks = tasks;
    snap.suggestions.clear();
    snap.next_ids.task = snap.next_ids.task.max(100);
    snap.next_ids.suggestion = snap.next_ids.suggestion.max(100);
    snap.next_ids.task_history = snap.next_ids.task_history.max(100);
}

/// Tasks stalled 17, 10 and 8 days, and a project whose look was yesterday, on the typical
/// brain (Sunday 2026-11-15):
/// - #12 "Buy the domain" in `website` (501), on you, due 3 days ago: it blocks #13 and #14,
///   has an open step #20 and a done one #21, six history rows, and open card #5; #13 has
///   open card #6;
/// - #31 "Write the launch post" in `book` (502), an agent's, its look yesterday;
/// - #40 "Sort the photos", in no project, `active`, p1;
/// - project `store` (503), its look yesterday, with hint "rename?": #50 on you, #51 an
///   agent's, #52 done; none of them stalled.
pub fn look_rows(b: &TypicalBrain, snap: &mut Snapshot) {
    let now = b.now().wall;
    let today = b.now().local_day;
    let day = |n: i64| UtcMs(now.0 - n * DAY);
    let yesterday = today.yesterday().unwrap();
    let mut store = project(503, "store");
    store.look_at = Some(yesterday);
    store.hint = Some("rename?".into());
    snap.projects
        .extend([project(501, "website"), project(502, "book"), store]);
    let in_project = |mut t: Task, p: i64, who: Option<Who>| {
        t.project_id = Some(ProjectId(p));
        t.who = who;
        t
    };
    let you = Some(Who::You);
    let agent = Some(Who::Agent);
    let mut domain = in_project(moved(12, "Buy the domain", now, 17), 501, you);
    domain.due = Some(today.checked_add((-3).days()).unwrap());
    let mut step = in_project(moved(20, "Compare registrars", now, 18), 501, None);
    step.parent_id = Some(TaskId(12));
    let mut done = in_project(moved(21, "Pick a registrar", now, 18), 501, None);
    done.parent_id = Some(TaskId(12));
    done.status = TaskStatus::Done;
    let mut post = in_project(moved(31, "Write the launch post", now, 10), 502, agent);
    post.look_at = Some(yesterday);
    let mut photos = moved(40, "Sort the photos", now, 8);
    photos.status = TaskStatus::Active;
    photos.priority = Some(Priority::P1);
    let mut old = in_project(moved(52, "Old listing", now, 30), 503, you);
    old.status = TaskStatus::Done;
    let tasks = vec![
        domain,
        in_project(moved(13, "Set up DNS", now, 1), 501, you),
        in_project(moved(14, "HTTPS", now, 1), 501, you),
        step,
        done,
        post,
        photos,
        in_project(moved(50, "Price the mugs", now, 2), 503, you),
        in_project(moved(51, "List the mugs", now, 2), 503, agent),
        old,
    ];
    with_tasks(snap, tasks);
    use HistoryKind::{Carded, NotNow, Shown};
    snap.task_history = vec![
        event(1, 12, day(16), Shown, None),
        event(2, 12, day(14), Shown, None),
        event(3, 12, UtcMs(day(14).0 + MIN), Carded, Some("#4")),
        event(4, 12, day(12), NotNow, None),
        event(5, 12, day(7), Shown, None),
        event(6, 12, UtcMs(day(7).0 + MIN), Carded, Some("#5")),
    ];
    snap.task_blocks = [(12, 13), (12, 14)]
        .into_iter()
        .map(|(t, b)| TaskBlock {
            task_id: TaskId(t),
            blocks_id: TaskId(b),
        })
        .collect();
    snap.suggestions = vec![card(5, 12), card(6, 13)];
}

/// Five tasks stalled 20, 19, 18, 17 and 16 days (#1 to #5), in no project, on the typical
/// brain.
pub fn five_stalled(b: &TypicalBrain, snap: &mut Snapshot) {
    let now = b.now().wall;
    let tasks = (1..=5)
        .map(|id| moved(id, &format!("Chore {id}"), now, 21 - id))
        .collect();
    with_tasks(snap, tasks);
}

/// The `nags` rows `changes` saves.
pub fn nags(changes: &[Change]) -> Vec<Nag> {
    changes
        .iter()
        .filter_map(|c| match c {
            Change::Nag(n) => Some(*n),
            _ => None,
        })
        .collect()
}

pub fn nag(task: i64, due: Date, day: Date) -> Nag {
    Nag {
        task_id: TaskId(task),
        due,
        day,
    }
}

// ---------- idle terminals ----------

/// Open terminal `id` named `name` in `cwd` (under the brain's home), running `command`
/// under `zsh`, opened at `opened` and touched at `touched`.
pub fn term(
    b: &TypicalBrain,
    id: i64,
    name: &str,
    cwd: &str,
    command: &str,
    opened: i64,
    touched: Option<i64>,
) -> Terminal {
    let g = generation();
    Terminal {
        id: TermId(id),
        server_pid: g.pid,
        server_start: g.start,
        pane_id: format!("%{}", 20 + id),
        opened_by: OpenedBy::Found,
        cwd: b.home.join(cwd).to_string_lossy().into_owned(),
        session_id: None,
        opened_at: UtcMs(opened),
        touched_at: touched.map(UtcMs),
        name: name.into(),
        note: None,
        timeout_at: None,
        shell: "zsh".into(),
        command: command.into(),
        command_since: UtcMs(opened),
        closed_at: None,
    }
}

/// D10's terminals at `b`'s time: #4 at its prompt, untouched for 5 h, and #7 running
/// `tail`, opened 3 h ago and never touched; and #8, touched an hour ago.
pub fn d10_terminals(b: &TypicalBrain) -> Vec<Terminal> {
    let now = b.now().wall.0;
    vec![
        term(
            b,
            4,
            "kite",
            "private/kite",
            "zsh",
            now - 9 * HOUR,
            Some(now - 5 * HOUR),
        ),
        term(
            b,
            7,
            "logs",
            "private/lantern",
            "tail",
            now - 3 * HOUR,
            None,
        ),
        term(
            b,
            8,
            "beacon",
            "private/beacon",
            "zsh",
            now - 9 * HOUR,
            Some(now - HOUR),
        ),
    ]
}

pub const IDLE_BLOCK: &str = "Idle terminals (untouched for 2 h or more; offer to close one that \
                          looks forgotten, as a suggestion with --do \"term close ID\"):\n\
                          - #4 kite · ~/private/kite · idle 5h · at its prompt\n\
                          - #7 logs · ~/private/lantern · idle 3h · running tail";
