//! No view panics for any data, size or input, and nothing a frame shows holds a control
//! character, a variation selector or a joiner (V9, V18).

use std::path::{Path, PathBuf};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use moa_core::UtcMs;
use moa_core::config::Form;
use moa_core::day::{DayRow, DayState};
use moa_core::live::DisplayState;
use moa_core::model::{
    Accepted, Activity, ActivityId, ActivityRow, ActivityWho, AgentKind, Choice, DayPlan, Draft,
    Group, Lifecycle, Location, Offer, PlanLine, PlanStatus, Priority, Project, ProjectId,
    ProjectStatus, Session, SessionId, Suggestion, SuggestionAction, SuggestionId,
    SuggestionStatus, Task, TaskId, TaskStatus, Who,
};
use moa_core::op::Done;
use moa_core::panel::View;
use moa_core::publish::{BrainRow, EventRow, FeedRow, LayoutRow, MoaRow, TermRow};
use moa_core::state::EventWhat;
use moa_view::ctx::Ctx;
use moa_view::data::{Data, SessionRow};
use moa_view::geometry::Size;
use moa_view::keys::Key;
use moa_view::line::{Line, Span};
use moa_view::panel::{Mouse, Panel, Screen};
use moa_view::text::width;
use moa_view::views::console::{self, Card, ConsoleUi};
use moa_view::views::worktree::Start;
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::sample::select;
use serde_json::{Value, json};

/// Thu 19 Nov 2026, 10:00 UTC.
const NOW: i64 = 1_795_082_400_000;
const DAY: i64 = 86_400_000;

fn s(text: &str) -> String {
    text.to_string()
}

/// A piece of text that has broken terminals or measured wrong.
fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "[a-zA-Z0-9 /<~.-]{0,8}",
        1 => select(vec![
            s("\u{1b}[31m"),
            s("\u{1b}"),
            s("\n"),
            s("\r\n"),
            s("\t"),
            s("\u{7f}"),
            s("\u{9b}"),
            s("\u{0}"),
            s("設計レビュー"),
            s("👨‍👩‍👧"),
            s("👍🏽"),
            s("⚠️"),
            s("🇮🇱"),
            s("🇮"),
            s("\u{200d}"),
            s("\u{fe0f}"),
            s("\u{fe0e}"),
            s("\u{e0041}"),
            s("🏴\u{e0067}\u{e0062}\u{e007f}"),
            s("\u{202e}"),
            s("\u{2028}"),
            s("e\u{301}"),
            s("\u{301}"),
            s("💤"),
            s("claude-"),
            s(""),
        ]),
    ]
}

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => vec(piece(), 0..6).prop_map(|parts| parts.concat()),
        1 => any::<String>(),
    ]
}

/// A moment: mostly within a year of now, sometimes at the ends of time.
fn at() -> impl Strategy<Value = UtcMs> {
    prop_oneof![
        8 => (NOW - 400 * DAY..NOW + 2 * DAY).prop_map(UtcMs),
        1 => select(vec![i64::MIN, i64::MAX, 0, -1]).prop_map(UtcMs),
        1 => any::<i64>().prop_map(UtcMs),
    ]
}

fn date() -> impl Strategy<Value = Date> {
    let today = jiff::civil::date(2026, 11, 19);
    prop_oneof![
        8 => (-400i64..400).prop_map(move |d| today
            .checked_add(jiff::Span::new().days(d))
            .expect("in range")),
        1 => select(vec![Date::MIN, Date::MAX]),
    ]
}

fn session_id(n: u8) -> SessionId {
    SessionId(uuid::Uuid::from_u128(
        0x5e55_0000_0000_4000_8000_0000_0000_0000 | u128::from(n),
    ))
}

fn folder() -> impl Strategy<Value = String> {
    prop_oneof![
        select(vec![
            s("/h"),
            s("/h/private/lantern"),
            s("/a/b/c/d/e"),
            s("~/private"),
            s("/"),
        ]),
        text(),
    ]
}

fn group_path() -> impl Strategy<Value = String> {
    prop_oneof![
        select(vec![
            s("Private"),
            s("Private/Lantern"),
            s("Work/Harbor/Deep/Er"),
            s("A//B/"),
            s("/"),
            s("Loose"),
        ]),
        text(),
    ]
}

fn session() -> impl Strategy<Value = SessionRow> {
    let who = (
        option::of(text()),
        option::of(folder()),
        option::of((1i64..6).prop_map(ProjectId)),
        option::of(text()),
        option::of(group_path()),
        select(vec![Lifecycle::Live, Lifecycle::Ended]),
        select(vec![
            Activity::Working,
            Activity::Idle,
            Activity::NeedsPermission,
            Activity::NeedsAnswer,
            Activity::Failed,
        ]),
        option::of(text()),
        option::of(text()),
    );
    let when = (
        option::of(at()),
        option::of(at()),
        option::of(at()),
        option::of(at()),
        at(),
        option::of(at()),
        select(vec![Location::Here, Location::Elsewhere]),
    );
    let row = (
        text(),
        option::of(text()),
        select(DisplayState::ALL.to_vec()),
        text(),
        any::<bool>(),
    );
    (who, when, row).prop_map(|(who, when, row)| {
        let (account, cwd, project_id, title, group_path, lifecycle, activity, why, prompt) = who;
        let (activity_at, last_turn_end_at, seen_at, asleep_at, created_at, last_seen_at, location) =
            when;
        let (handle, project, display_state, row_why, adopted) = row;
        SessionRow {
            session: Session {
                id: session_id(0),
                agent_kind: AgentKind::Claude,
                account,
                start_cwd: cwd.clone(),
                cwd,
                project_id,
                title,
                title_locked: false,
                group_path,
                lifecycle,
                activity,
                activity_at,
                activity_why: why,
                last_prompt: prompt,
                last_turn_end_at,
                seen_at,
                asleep_at,
                archived_at: None,
                location,
                resume_failed: false,
                created_at,
                last_seen_at,
            },
            handle,
            project,
            display_state,
            why: row_why,
            adopted,
        }
    })
}

fn task() -> impl Strategy<Value = Task> {
    let what = (
        option::of((1i64..6).prop_map(ProjectId)),
        text(),
        select(vec![
            TaskStatus::Idea,
            TaskStatus::Todo,
            TaskStatus::Active,
            TaskStatus::Waiting,
            TaskStatus::Blocked,
            TaskStatus::Done,
            TaskStatus::Dropped,
        ]),
        option::of(text()),
        option::of(text()),
        option::of(select(vec![Who::You, Who::Agent, Who::Other])),
        option::of(select(vec![Priority::P0, Priority::P1, Priority::P2])),
        option::of((0u8..14).prop_map(session_id)),
    );
    let when = (
        option::of(date()),
        option::of(date()),
        at(),
        option::of(at()),
    );
    (what, when).prop_map(|(what, when)| {
        let (project_id, title, status, blocked_on, note, who, priority, session_id) = what;
        let (today, due, created_at, done_at) = when;
        Task {
            id: TaskId(0),
            project_id,
            title,
            status,
            blocked_on,
            today,
            session_id,
            note,
            who,
            due,
            priority,
            created_at,
            updated_at: created_at,
            done_at,
            parent_id: None,
            moved_at: created_at,
            look_at: None,
        }
    })
}

fn project() -> impl Strategy<Value = Project> {
    (
        text(),
        option::of(folder()),
        select(vec![
            ProjectStatus::Idea,
            ProjectStatus::Active,
            ProjectStatus::Paused,
            ProjectStatus::Done,
        ]),
        option::of(text()),
        option::of(date()),
        at(),
    )
        .prop_map(
            |(name, path, status, summary, last_activity_on, created_at)| Project {
                id: ProjectId(0),
                name,
                path,
                status,
                summary,
                last_activity_on,
                created_at,
                updated_at: created_at,
                look_at: None,
                hint: None,
            },
        )
}

/// A suggestion in any status: plain, or with 0 to 10 choices of odd labels (some running
/// an action; a 10th, which the core refuses, gets no button), for a task or none (some not
/// in the data), flagged or not, with any label chosen.
fn suggestion() -> impl Strategy<Value = Suggestion> {
    let action = SuggestionAction {
        verb: s("note"),
        args: vec![s("Kite"), s("x")],
    };
    let choice = (text(), any::<bool>()).prop_map(move |(label, acts)| Choice {
        label,
        actions: if acts {
            vec![action.clone()]
        } else {
            Vec::new()
        },
    });
    (
        text(),
        select(vec![
            SuggestionStatus::Open,
            SuggestionStatus::Accepted,
            SuggestionStatus::Rejected,
            SuggestionStatus::Later,
            SuggestionStatus::Closed,
        ]),
        option::of(text()),
        at(),
        (
            option::of((1i64..12).prop_map(TaskId)),
            prop_oneof![1 => Just(Vec::new()), 2 => vec(choice, 0..=10)],
            option::of(text()),
            option::of(text()),
        ),
    )
        .prop_map(
            |(text, status, result, created_at, (task_id, choices, chosen, invalid))| Suggestion {
                id: SuggestionId(0),
                text,
                status,
                actions: Vec::new(),
                actions_raw: None,
                actions_invalid: invalid,
                result,
                created_at,
                resolved_at: None,
                task_id,
                choices,
                chosen,
            },
        )
}

fn activity_row() -> impl Strategy<Value = ActivityRow> {
    (
        at(),
        select(vec![
            ActivityWho::Brain,
            ActivityWho::Session,
            ActivityWho::You,
        ]),
        text(),
    )
        .prop_map(|(at, who, text)| ActivityRow {
            id: ActivityId(0),
            at,
            who,
            text,
            ref_kind: None,
            ref_id: None,
        })
}

fn brain() -> impl Strategy<Value = BrainRow> {
    (
        text(),
        vec(folder(), 0..3),
        vec(text(), 0..3),
        option::of(text()),
        vec(group_path(), 0..3),
        any::<bool>(),
        prop_oneof![select(vec![0, 7_200_000, i64::MAX, -1]), any::<i64>()],
    )
        .prop_map(
            |(name, folders, accounts, open_account, folded, tab, terminal_idle_ms)| BrainRow {
                name,
                folders,
                accounts,
                open_account,
                folded,
                picker: if tab { Form::Tab } else { Form::Popup },
                terminal_idle_ms,
            },
        )
}

/// A `layouts` row: a name, its leaves (any text, as a hand-written file might hold), and
/// whether it is current or broken; its index is set by the data.
fn layout() -> impl Strategy<Value = LayoutRow> {
    (text(), vec(text(), 0..4), any::<bool>(), option::of(text())).prop_map(
        |(name, leaves, current, error)| LayoutRow {
            name,
            index: 0,
            leaves,
            current,
            error,
        },
    )
}

fn data() -> impl Strategy<Value = Data> {
    (
        vec(session(), 0..14),
        vec(group_path(), 0..4),
        vec(project(), 0..6),
        vec(task(), 0..10),
        vec(suggestion(), 0..4),
        vec(activity_row(), 0..12),
        option::of(brain()),
        vec(layout(), 0..5),
        option::of(text()),
    )
        .prop_map(
            |(sessions, groups, projects, tasks, suggestions, activity, brain, layouts, broken)| {
                let mut data = Data::default();
                for (n, mut row) in (0u8..).zip(sessions) {
                    row.session.id = session_id(n);
                    data.sessions.insert(row.session.id, row);
                }
                for path in groups {
                    let group = Group {
                        path: path.clone(),
                        collapsed: false,
                        created_at: UtcMs(NOW),
                    };
                    data.groups.insert(path, group);
                }
                for (n, mut p) in (1i64..).zip(projects) {
                    p.id = ProjectId(n);
                    data.projects.insert(p.id, p);
                }
                for (n, mut t) in (1i64..).zip(tasks) {
                    t.id = TaskId(n);
                    data.tasks.insert(t.id, t);
                }
                for (n, mut sg) in (1i64..).zip(suggestions) {
                    sg.id = SuggestionId(n);
                    data.suggestions.insert(sg.id, sg);
                }
                for (n, mut a) in (1i64..).zip(activity) {
                    a.id = ActivityId(n);
                    data.activity.insert(a.id, a);
                }
                data.brain = brain;
                // Indexes out of order, as the rows are by name, and one as large as can be.
                for (n, mut l) in (0usize..).zip(layouts) {
                    l.index = if n == 4 { usize::MAX } else { (n * 3) % 5 };
                    data.layouts.insert(format!("{n}{}", l.name), l);
                }
                data.layouts_error = broken;
                data
            },
        )
}

/// A task id in the data's range, some of them not in it.
fn task_id() -> impl Strategy<Value = TaskId> {
    (1i64..=12).prop_map(TaskId)
}

fn plan_line() -> impl Strategy<Value = PlanLine> {
    (task_id(), text()).prop_map(|(task, reason)| PlanLine { task, reason })
}

/// A draft of 0 to 5 lines and spares, and an offer on any of the tasks.
fn draft() -> impl Strategy<Value = Draft> {
    (
        vec(plan_line(), 0..=5),
        vec(plan_line(), 0..=5),
        option::of((task_id(), text()).prop_map(|(task, step)| Offer { task, step })),
        at(),
    )
        .prop_map(|(lines, spares, offer, at)| Draft {
            lines,
            spares,
            offer,
            at,
        })
}

/// A `day` row of any state, with any plan (not caring that they agree), as a reconnect or a
/// bug might leave them. The flag is whether its day is the context's today.
fn day_row() -> impl Strategy<Value = (bool, DayRow)> {
    let plan = (
        date(),
        select(vec![
            PlanStatus::Draft,
            PlanStatus::Accepted,
            PlanStatus::NoneToday,
        ]),
        option::of(draft()),
        option::of(
            (
                draft(),
                vec(task_id(), 0..=5),
                any::<bool>(),
                option::of(task_id()),
                at(),
            )
                .prop_map(|(drafted, lines, offer_added, step, at)| Accepted {
                    drafted,
                    lines,
                    offer_added,
                    step,
                    at,
                }),
        ),
        at(),
        at(),
    )
        .prop_map(
            |(day, status, draft, accepted, created_at, updated_at)| DayPlan {
                day,
                status,
                draft,
                accepted,
                created_at,
                updated_at,
            },
        );
    (
        prop_oneof![4 => Just(true), 1 => Just(false)],
        date(),
        select(vec![
            DayState::Drafting,
            DayState::Ready,
            DayState::Accepted,
            DayState::NoneToday,
            DayState::NoDraft,
        ]),
        any::<bool>(),
        option::of(plan),
    )
        .prop_map(|(today, day, state, change, plan)| {
            (
                today,
                DayRow {
                    day,
                    state,
                    change,
                    plan,
                },
            )
        })
}

fn yes(_: &Path) -> bool {
    true
}

fn no(_: &Path) -> bool {
    false
}

fn ctx() -> impl Strategy<Value = Ctx> {
    (
        NOW - 400 * DAY..NOW + 400 * DAY,
        any::<bool>(),
        any::<u64>(),
        any::<bool>(),
    )
        .prop_map(|(now, utc, tick, dirs)| {
            let tz = if utc {
                TimeZone::UTC
            } else {
                TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").expect("a zone")
            };
            let is_dir: fn(&Path) -> bool = if dirs { yes } else { no };
            Ctx::at(UtcMs(now), tz, tick, PathBuf::from("/h"), is_dir)
        })
}

#[derive(Clone, Debug)]
enum Input {
    Key(Key),
    Mouse(Mouse),
    Blur,
    Paste(String),
    Reply(String),
}

fn key() -> impl Strategy<Value = Key> {
    prop_oneof![
        4 => select(vec![
            Key::Enter,
            Key::Esc,
            Key::Backspace,
            Key::Tab,
            Key::BackTab,
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::Ctrl('u'),
            Key::Ctrl('w'),
        ]),
        6 => select("jkgGnN+mrDaxRdyqt123456hlop /~ ".chars().collect::<Vec<_>>()).prop_map(Key::Char),
        1 => any::<char>().prop_map(Key::Char),
        1 => any::<char>().prop_map(Key::Ctrl),
    ]
}

fn input() -> impl Strategy<Value = Input> {
    let cell = (0u16..260, 0u16..70);
    prop_oneof![
        10 => key().prop_map(Input::Key),
        2 => cell.prop_map(|(x, y)| Input::Mouse(Mouse::Click { x, y })),
        2 => (0u16..260, 0u16..70).prop_map(|(x, y)| Input::Mouse(Mouse::Move { x, y })),
        2 => (0u16..260, 0u16..70).prop_map(|(x, y)| Input::Mouse(Mouse::Drag { x, y })),
        1 => (0u16..260, 0u16..70).prop_map(|(x, y)| Input::Mouse(Mouse::Release { x, y })),
        1 => Just(Input::Mouse(Mouse::WheelUp)),
        1 => Just(Input::Mouse(Mouse::WheelDown)),
        1 => Just(Input::Blur),
        1 => text().prop_map(Input::Paste),
        1 => text().prop_map(Input::Reply),
    ]
}

/// What the loop does for the new-worktree popup: answers its question about the accounts
/// for the folder on its project line with `accounts`, the first of them the rule's pick.
fn answer_accounts(panel: &mut Panel, data: &Data, accounts: &[String]) {
    let Some(folder) = panel.wants_accounts(data) else {
        return;
    };
    panel.accounts_asked(folder, 7);
    let pick = accounts.first();
    let done = Done {
        text: String::new(),
        data: serde_json::json!({ "pick": pick, "accounts": accounts }),
    };
    panel.replied(7, Ok(done));
}

/// What makes a span unsafe to draw.
fn bad(c: char) -> bool {
    c.is_control() || c == '\u{fe0f}' || c == '\u{200d}'
}

fn check_span(span: &Span, what: &str) -> Result<(), TestCaseError> {
    prop_assert!(
        !span.text.chars().any(bad),
        "{what} holds a control character: {:?}",
        span.text
    );
    Ok(())
}

fn check_line(line: &Line, max: usize, what: &str) -> Result<(), TestCaseError> {
    for span in &line.spans {
        check_span(span, what)?;
    }
    if let Some(chip) = &line.chip {
        check_span(chip, what)?;
    }
    let w = width(&line.text());
    prop_assert!(
        w <= max,
        "{what} is {w} cells, over {max}: {:?}",
        line.text()
    );
    Ok(())
}

/// Checks a frame built at `now`: safe text, lines within their parts, and a wake-up that is
/// never already past (V10).
fn check(screen: &Screen, now: UtcMs) -> Result<(), TestCaseError> {
    let g = screen.geometry;
    prop_assert!(
        screen.wake_at.is_none_or(|t| t > now),
        "wakes at {:?}, not after {now:?}",
        screen.wake_at
    );
    if let Some(title) = &screen.title {
        prop_assert!(!title.chars().any(bad), "title {title:?}");
    }
    if let Some((names, _)) = &screen.tabs {
        for name in names {
            prop_assert!(!name.chars().any(bad), "tab {name:?}");
        }
    }
    if let Some(brand) = &screen.brand {
        check_span(brand, "the brand")?;
    }
    let body = usize::from(g.body.w.max(10));
    let head = g.head.unwrap_or_default();
    prop_assert!(screen.head.len() <= usize::from(head.h));
    for line in &screen.head {
        check_line(line, body, "a head line")?;
    }
    let input = g.input.unwrap_or_default();
    if let Some((x, y)) = screen.cursor {
        prop_assert!(
            head.contains(x, y) || input.contains(x, y),
            "the cursor ({x}, {y}) is outside {head:?} and {input:?}"
        );
    }
    prop_assert!(screen.input.is_none() || input.h > 0);
    let bar = g.bar.unwrap_or_default();
    prop_assert!(screen.bar.len() <= usize::from(bar.h));
    for line in screen.input.iter().chain(&screen.bar) {
        check_line(line, body, "an input or bar line")?;
    }
    prop_assert!(screen.body.len() <= usize::from(g.body.h));
    for (line, _) in &screen.body {
        check_line(line, body, "a body line")?;
    }
    let strip = g.strip.unwrap_or_default();
    prop_assert!(screen.strip.len() <= usize::from(strip.h));
    for line in screen.strip.iter().chain(&screen.rule) {
        check_line(line, usize::from(strip.w), "a strip line")?;
    }
    check_span(&screen.footer, "the footer")
}

/// A `terms` row: odd names, folders and notes, any moments, any flags.
fn term_row() -> impl Strategy<Value = TermRow> {
    let words = (
        text(),
        folder(),
        text(),
        option::of(text()),
        option::of(text()),
    );
    let when = (at(), at(), option::of(at()), option::of(at()));
    let flags = (any::<bool>(), any::<bool>(), 0i64..6);
    (words, when, flags).prop_map(|(words, when, flags)| {
        let (name, folder, command, session, note) = words;
        let (since, opened_at, touched_at, timeout_at) = when;
        let (running, active, id) = flags;
        TermRow {
            name,
            id,
            folder,
            command,
            running,
            since: since.0,
            opened_at: opened_at.0,
            touched_at: touched_at.map(|t| t.0),
            active,
            opened_by: s("you"),
            session,
            note,
            timeout_at: timeout_at.map(|t| t.0),
        }
    })
}

/// Any JSON, its object keys the ones a `feed` body is read by.
fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        text().prop_map(Value::from),
    ];
    let keys = vec![
        "text", "title", "input", "command", "entries", "content", "status", "options", "kind",
        "name", "reports",
    ];
    leaf.prop_recursive(3, 24, 4, move |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::from),
            vec((select(keys.clone()), inner), 0..4)
                .prop_map(|kv| Value::Object(kv.into_iter().map(|(k, v)| (s(k), v)).collect())),
        ]
    })
}

/// A `permission` row's body: an odd title, and options of any kind (one nobody knows too)
/// with odd names, or a name missing.
fn permission_body() -> impl Strategy<Value = Value> {
    let kinds = vec![
        "allow_once",
        "allow_always",
        "reject_once",
        "reject_always",
        "other",
        "",
    ];
    let option = (select(kinds), option::of(text())).prop_map(|(kind, name)| match name {
        Some(name) => json!({ "kind": kind, "name": name }),
        None => json!({ "kind": kind }),
    });
    (text(), vec(option, 0..5))
        .prop_map(|(title, options)| json!({ "title": title, "options": options }))
}

/// A `feed` row's body: any JSON, or one shaped as a text, tool, plan or permission row with
/// odd text, or a prompt that carried any count of session reports.
fn feed_body() -> impl Strategy<Value = Value> {
    prop_oneof![
        2 => json_value(),
        2 => permission_body(),
        2 => text().prop_map(|t| json!({ "text": t })),
        2 => (-1i64..7, text()).prop_map(|(id, t)| json!({ "id": id, "text": t })),
        2 => (text(), prop_oneof![0u64..5, any::<u64>()])
            .prop_map(|(t, n)| json!({ "text": t, "reports": n })),
        2 => (text(), text(), any::<bool>()).prop_map(|(title, command, raw)| {
            let input = json!({ "command": command });
            let input = if raw { input } else { Value::from(input.to_string()) };
            json!({ "title": title, "kind": "execute", "input": input })
        }),
        1 => vec((text(), select(vec!["pending", "in_progress", "completed", "?"])), 0..5)
            .prop_map(|entries| {
                let entries: Vec<Value> = entries
                    .into_iter()
                    .map(|(content, status)| json!({ "content": content, "status": status }))
                    .collect();
                json!({ "entries": entries })
            }),
    ]
}

/// A `feed` row of any kind (one nobody knows too), state and thread.
fn feed_row() -> impl Strategy<Value = FeedRow> {
    let kinds = vec![
        "you",
        "moa",
        "thought",
        "tool",
        "plan",
        "system",
        "error",
        "permission",
        "suggestion",
        "nope",
        "",
    ];
    let states = vec![
        "pending",
        "in_progress",
        "completed",
        "failed",
        "cancelled",
        "allow_once",
        "allow_always",
        "reject_once",
        "reject_always",
        "?",
    ];
    let thread = prop_oneof![4 => select(vec![s("0193ab12-a"), s("0193b4f0-b")]), 1 => text()];
    (
        select(kinds),
        feed_body(),
        option::of(select(states)),
        any::<bool>(),
        thread,
        at(),
    )
        .prop_map(|(kind, body, state, automatic, thread, at)| FeedRow {
            id: 0,
            thread,
            at: at.0,
            kind: s(kind),
            message_id: None,
            automatic,
            body,
            state: state.map(s),
        })
}

fn event_row() -> impl Strategy<Value = EventRow> {
    let whats = vec![
        EventWhat::Started,
        EventWhat::Ended,
        EventWhat::NeedsYou,
        EventWhat::Finished,
        EventWhat::Asleep,
    ];
    (0u8..16, select(whats), at()).prop_map(|(n, what, at)| EventRow {
        seq: 0,
        at: at.0,
        session: session_id(n),
        what,
    })
}

/// moa's state row: every phase, an odd one, odd threads and reasons, requests waiting, any
/// count of session reports waiting, auto on or off, and any count of unread replies.
fn moa_row() -> impl Strategy<Value = MoaRow> {
    (
        prop_oneof![
            4 => select(vec![s("off"), s("starting"), s("ready"), s("thinking"), s("failed")]),
            1 => text(),
        ],
        option::of(text()),
        option::of(text()),
        prop_oneof![0u32..5, any::<u32>()],
        // Rows' ids are 1 to 40: some it waits on are drawn, some not.
        vec(-1i64..45, 0..4),
        any::<bool>(),
        prop_oneof![0u32..5, any::<u32>()],
    )
        .prop_map(
            |(phase, thread, why, queued, asking, auto, unread)| MoaRow {
                phase,
                thread,
                why,
                queued,
                asking,
                auto,
                unread,
            },
        )
}

/// The console's data and panel memory: sessions, rows (some paged in, overlapping the
/// tail), session events, cards and errors, and the tasks and suggestions cards name.
fn console_data() -> impl Strategy<Value = (Data, ConsoleUi)> {
    (
        vec(session(), 0..6),
        vec(feed_row(), 0..40),
        vec(event_row(), 0..20),
        vec((at(), text(), text()), 0..4),
        vec((at(), text()), 0..4),
        0usize..40,
        vec(text(), 0..9),
        option::of(0usize..9),
        option::of(moa_row()),
        text(),
        (vec(task(), 0..6), vec(suggestion(), 0..6)),
    )
        .prop_map(
            |(
                sessions,
                rows,
                events,
                cards,
                errors,
                paged,
                bar,
                focus,
                moa,
                draft,
                (tasks, suggestions),
            )| {
                let mut data = Data::default();
                for (n, mut row) in (0u8..).zip(sessions) {
                    row.session.id = session_id(n);
                    data.sessions.insert(row.session.id, row);
                }
                // Suggestion cards' rows name ids 1 to 6 (and some not made).
                for (n, mut t) in (1i64..).zip(tasks) {
                    t.id = TaskId(n);
                    data.tasks.insert(t.id, t);
                }
                for (n, mut sg) in (1i64..).zip(suggestions) {
                    sg.id = SuggestionId(n);
                    data.suggestions.insert(sg.id, sg);
                }
                let mut ui = ConsoleUi::default();
                for (id, mut row) in (1i64..).zip(rows) {
                    row.id = id;
                    if id <= paged as i64 {
                        ui.older.insert(id, row.clone());
                    }
                    if id + 5 > paged as i64 {
                        data.feed.insert(id, row);
                    }
                }
                for (seq, mut e) in (1u64..).zip(events) {
                    e.seq = seq;
                    data.events.insert(seq, e);
                }
                // The bar's commands are odd text too, and the focus is any index (in range or not).
                ui.focus = focus.map(|i| u16::try_from(i).unwrap_or(0));
                data.bar = Some(moa_core::publish::BarRow {
                    commands: bar,
                    by: "you".into(),
                });
                data.touch();
                ui.cards = cards
                    .into_iter()
                    .map(|(at, line, text)| Card { at, line, text })
                    .collect();
                ui.errors = errors;
                data.moa = moa;
                ui.draft.set(draft);
                (data, ui)
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The console, for random kinds, bodies, threads, events, cards and errors, at any width
    /// from 10 to 200: no panic, no control character, no line over the width, and every
    /// button a span names is one it made.
    #[test]
    fn console_never_panics(
        (data, ui) in console_data(),
        ctx in ctx(),
        w in 10u16..=200,
    ) {
        let view = console::build(&data, &ctx, &ui, true, w);
        for line in &view.lines {
            check_line(line, usize::from(w), "a console line")?;
            let cells: usize = line.spans.iter().map(|s| width(&s.text)).sum();
            prop_assert!(cells <= usize::from(w), "spans over {w}: {:?}", line.text());
            for span in &line.spans {
                prop_assert!(span.button.is_none_or(|b| usize::from(b) < view.buttons.len()));
            }
        }
        // The bar (B5), on at most its rows, and Tab's order, in the same bounds.
        prop_assert!(view.bar.len() <= console::BAR_ROWS);
        for line in &view.bar {
            check_line(line, usize::from(w), "a bar line")?;
            let cells: usize = line.spans.iter().map(|s| width(&s.text)).sum();
            prop_assert!(cells <= usize::from(w), "bar over {w}: {:?}", line.text());
        }
        let order = view.order(0..view.lines.len());
        for b in &order {
            prop_assert!(usize::from(*b) < view.buttons.len());
        }
        // Each button the lines draw, wrapped over lines or not: on lines next to each other,
        // its first cell (`[`) on the first of them, and one Tab stop, in reading order.
        let mut drawn: std::collections::BTreeMap<u16, Vec<(usize, String)>> = Default::default();
        for (i, line) in view.lines.iter().enumerate() {
            for span in &line.spans {
                if let Some(b) = span.button {
                    drawn.entry(b).or_default().push((i, span.text.clone()));
                }
            }
        }
        for (b, pieces) in &drawn {
            let (first, last) = (pieces[0].0, pieces[pieces.len() - 1].0);
            let lines: std::collections::BTreeSet<usize> = pieces.iter().map(|p| p.0).collect();
            prop_assert_eq!(lines.len(), last - first + 1, "button {} on lines {:?}", b, lines);
            if lines.len() > 1 {
                prop_assert!(pieces[0].1.starts_with('['), "button {} starts {:?}", b, pieces);
            }
            prop_assert_eq!(order.iter().filter(|o| *o == b).count(), 1, "button {} stops", b);
        }
        let starts: Vec<usize> = order
            .iter()
            .filter_map(|b| drawn.get(b).map(|p| p[0].0))
            .collect();
        prop_assert!(starts.is_sorted(), "Tab's stops out of reading order: {:?}", starts);
        // The head line (F23), up or not, with or without new lines below; the input line,
        // its cursor within it.
        for (up, new) in [(true, 0), (false, 0), (true, 3), (true, usize::MAX)] {
            let head = console::head(&data, &ctx, up, &ui.answered, new, w);
            check_line(&head, usize::from(w), "the head line")?;
            // While a request waits, the state is `⚠ answer`, which doesn't spin.
            let spins = data.moa.as_ref().is_some_and(|m| m.phase == "thinking" && m.asking.iter().all(|id| ui.answered.contains(id)));
            prop_assert_eq!(head.animated, up && spins);
        }
        let (input, at) = console::input(&ui, w);
        check_line(&input, usize::from(w), "the input line")?;
        prop_assert!(at <= usize::from(w), "the cursor at {at}, past {w}");
        // Scrolling and the history never panic, and the window stays in the lines.
        let mut ui = ui;
        for (rows, by) in [(5, -7), (0, -1), (1, 3), (30, -100), (12, 400)] {
            ui.scroll(&view, rows, by);
            let win = ui.window(&view, rows);
            prop_assert!(win.top <= win.end && win.end <= view.lines.len());
            prop_assert!(win.end - win.top + usize::from(win.more > 0) <= rows);
        }
        console::history(&data, &ui);
        // The palette (F23), for any draft, session names and width: at most its rows, and
        // each line within the width, whatever rows the screen gives it.
        let typed = ui.draft.text.clone();
        for draft in ["/".to_string(), "/resume ".into(), "/layout apply ".into(), format!("/{typed}"), format!("/archive {typed}"), format!("/focus '{typed}")] {
            ui.draft.set(draft.clone());
            let Some(p) = console::palette(&data, &ui) else { continue };
            prop_assert!(!p.entries.is_empty() && p.entries.len() <= console::PALETTE_ROWS);
            prop_assert!(draft.is_char_boundary(p.from));
            for rows in [0, 1, 3, 8, 20] {
                for pick in [0, 2, usize::MAX] {
                    let lines = console::palette_lines(&p, pick, rows, w);
                    prop_assert!(lines.len() <= rows.min(p.entries.len()));
                    for line in &lines {
                        check_line(line, usize::from(w), "a palette line")?;
                    }
                }
            }
        }
    }

    /// The terminals view, for 0 to 60 terminals with odd names at any width from 20 to 200:
    /// no panic, no control character, no line over the width, and a wake-up never in the
    /// past; its keys never panic either.
    #[test]
    fn terms_view_never_panics_or_overflows(
        rows in vec(term_row(), 0..60),
        brain in option::of(brain()),
        ctx in ctx(),
        size in (20u16..200, 4u16..40).prop_map(|(w, h)| Size { w, h }),
        inputs in vec(input(), 12),
    ) {
        let mut data = Data::default();
        for (n, row) in (0u32..).zip(rows) {
            data.terms.insert(format!("%{n}"), row);
        }
        data.brain = brain;
        data.touch();
        let mut panel = Panel::new(View::Terms);
        check(&panel.screen(&data, &ctx, size), ctx.now)?;
        for input in &inputs {
            match input {
                Input::Key(k) => {
                    panel.key(*k, &data, &ctx, size);
                }
                Input::Mouse(m) => {
                    panel.mouse(*m, &data, &ctx, size);
                }
                Input::Blur => {
                    panel.blur(&data);
                }
                Input::Paste(text) => panel.paste(text),
                Input::Reply(text) => {
                    panel.replied(0, Err(text.clone()));
                }
            }
            check(&panel.screen(&data, &ctx, size), ctx.now)?;
        }
        // The lines themselves, at the build width.
        for line in moa_view::views::terms::lines(&data, &ctx, size.w) {
            check_line(&line, usize::from(size.w), "a terminals line")?;
        }
    }

    #[test]
    fn views_never_panic_or_leak_control_characters(
        data in data(),
        day in option::of(day_row()),
        ctx in ctx(),
        size in (0u16..250, 0u16..60).prop_map(|(w, h)| Size { w, h }),
        inputs in vec(input(), 20),
        accounts in vec(text(), 0..5),
    ) {
        // The `day` row: its day is the context's four times in five.
        let mut data = data;
        data.day = day.map(|(today, mut row)| {
            if today {
                row.day = ctx.today;
            }
            row
        });
        data.touch();
        for &view in View::ALL {
            let mut panel = Panel::new(view);
            if view == View::Worktree {
                // Start on a project, so the account line has a place to be asked for.
                panel.set_start(Start {
                    folder: None,
                    project: data.projects.keys().next().copied(),
                });
            }
            answer_accounts(&mut panel, &data, &accounts);
            check(&panel.screen(&data, &ctx, size), ctx.now)?;
            for input in &inputs {
                match input {
                    Input::Key(k) => {
                        panel.key(*k, &data, &ctx, size);
                    }
                    Input::Mouse(m) => {
                        panel.mouse(*m, &data, &ctx, size);
                    }
                    Input::Blur => {
                        panel.blur(&data);
                    }
                    Input::Paste(text) => panel.paste(text),
                    Input::Reply(text) => {
                        panel.replied(0, Err(text.clone()));
                    }
                }
                answer_accounts(&mut panel, &data, &accounts);
                check(&panel.screen(&data, &ctx, size), ctx.now)?;
            }
        }
    }
}
