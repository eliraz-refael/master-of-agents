//! The big picture, on the Lantern fixture: its model, the collapsed project rows and how
//! they sort, an opened project's tasks and steps, the due chips and wrapping, and the keys
//! on its rows.

use std::path::PathBuf;

use jiff::civil::date;
use moa_core::UtcMs;
use moa_core::model::{ProjectId, TaskId};
use moa_core::op::{Op, TaskSet};
use moa_core::panel::View;
use moa_core::publish::Topic;
use moa_view::ctx::Ctx;
use moa_view::data::Data;
use moa_view::fixture::{coach_rows, lantern, session};
use moa_view::geometry::Size;
use moa_view::keys::Key;
use moa_view::line::{Item, Line, Span, Tone, debug_lines};
use moa_view::panel::{Out, Panel};
use moa_view::text;
use moa_view::views::plan::Group;
use moa_view::views::{self, Face, ViewUi};

/// The plan as it opens: every project collapsed.
fn plan(data: &Data, ctx: &Ctx, width: u16) -> Vec<Line> {
    views::plan::build(data, ctx, &ViewUi::default(), width)
}

/// Every project and the tasks with none opened.
fn all_open(data: &Data) -> ViewUi {
    let mut plan_open: std::collections::BTreeSet<Group> =
        data.projects.keys().map(|id| Group::Project(*id)).collect();
    plan_open.insert(Group::None);
    ViewUi {
        plan_open,
        ..ViewUi::default()
    }
}

/// The plan with every project opened.
fn open_plan(data: &Data, ctx: &Ctx, width: u16) -> Vec<Line> {
    views::plan::build(data, ctx, &all_open(data), width)
}

/// The plan with only `groups` opened.
fn plan_with(data: &Data, ctx: &Ctx, groups: &[Group], width: u16) -> Vec<Line> {
    let ui = ViewUi {
        plan_open: groups.iter().copied().collect(),
        ..ViewUi::default()
    };
    views::plan::build(data, ctx, &ui, width)
}

/// The Lantern fixture with what the coach reads (`coach_rows`).
fn coached() -> (Data, Ctx) {
    let (mut data, ctx) = lantern();
    coach_rows(&mut data);
    (data, ctx)
}

/// The project rows, in order.
fn project_rows(lines: &[Line]) -> Vec<String> {
    lines
        .iter()
        .filter(|l| matches!(l.item, Some(Item::Project(_) | Item::NoProject)))
        .map(Line::text)
        .collect()
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(Line::text).collect()
}

/// The index of the line holding `needle`.
fn at(lines: &[Line], needle: &str) -> usize {
    lines
        .iter()
        .position(|l| l.text().contains(needle))
        .unwrap_or_else(|| panic!("no line holds {needle:?}:\n{}", debug_lines(lines)))
}

fn line_with<'a>(lines: &'a [Line], needle: &str) -> &'a Line {
    &lines[at(lines, needle)]
}

/// Changes task `id`'s row as the daemon would publish it.
fn reshape_task(data: &mut Data, id: i64, f: impl FnOnce(&mut serde_json::Value)) {
    let mut row = serde_json::to_value(&data.tasks[&TaskId(id)]).expect("a row");
    row["key"] = serde_json::json!(id.to_string());
    f(&mut row);
    data.upsert(Topic::Tasks, vec![row]);
}

/// Changes project `id`'s row as the daemon would publish it.
fn reshape_project(data: &mut Data, id: i64, f: impl FnOnce(&mut serde_json::Value)) {
    let mut row = serde_json::to_value(&data.projects[&ProjectId(id)]).expect("a row");
    row["key"] = serde_json::json!(id.to_string());
    f(&mut row);
    data.upsert(Topic::Projects, vec![row]);
}

/// Every open task as moved just now: nothing is stalled.
fn nothing_stalled(data: &mut Data, ctx: &Ctx) {
    let ids: Vec<i64> = data.tasks.keys().map(|id| id.0).collect();
    for id in ids {
        reshape_task(data, id, |row| row["moved_at"] = serde_json::json!(ctx.now));
    }
}

/// A local wall time in `ctx`'s zone.
fn local(ctx: &Ctx, day: jiff::civil::Date, hour: i8, minute: i8) -> UtcMs {
    let zoned = day
        .at(hour, minute, 0, 0)
        .to_zoned(ctx.tz.clone())
        .expect("in range");
    UtcMs(zoned.timestamp().as_millisecond())
}

// ---------- the model ----------

#[test]
fn plan_model() {
    let (data, ctx) = lantern();
    insta::assert_snapshot!("plan_model", debug_lines(&plan(&data, &ctx, 80)));
}

#[test]
fn plan_model_opened() {
    let (data, ctx) = coached();
    insta::assert_snapshot!(
        "plan_model_opened",
        debug_lines(&open_plan(&data, &ctx, 80))
    );
}

// ---------- the collapsed rows ----------

#[test]
fn collapsed_by_default_one_row_per_project() {
    let (data, ctx) = lantern();
    let lines = plan(&data, &ctx, 80);
    assert_eq!(
        texts(&lines),
        vec![
            "Fri 13 Nov · ✓ 1 done today",
            "",
            "! Lantern ⠸        2 on you · 1 agent · 1 waiting · 11d stalled",
            "▸ Kite             2 on you · 1 waiting · 11d stalled",
            "▸ -                1 waiting",
            "",
            "no open tasks: Harbor",
        ],
        "{}",
        debug_lines(&lines)
    );
    let items: Vec<Option<Item>> = lines.iter().map(|l| l.item.clone()).collect();
    assert_eq!(
        items[2..5],
        [
            Some(Item::Project(ProjectId(1))),
            Some(Item::Project(ProjectId(2))),
            Some(Item::NoProject),
        ]
    );
    // No task or session row shows, and the keys' hint is the footer's alone.
    assert!(
        lines
            .iter()
            .all(|l| !matches!(l.item, Some(Item::Task(_) | Item::Session(_))))
    );
    assert!(!texts(&lines).iter().any(|l| l.contains("d done")));
}

#[test]
fn a_project_row_shows_counts_stall_spinner_and_hint() {
    let (data, ctx) = coached();
    let lines = plan(&data, &ctx, 80);

    // Needs you: the blinking mark, bold in the warn tone; an agent working: the spinner;
    // the most stalled task's days; moa's hint against the right edge, dim.
    let row = line_with(&lines, "Lantern");
    assert_eq!(
        row.text(),
        "! Lantern ⠸        2 on you · 1 agent · 1 waiting · 17d stalled          rename?"
    );
    assert_eq!(text::width(&row.text()), 80);
    assert_eq!(row.item, Some(Item::Project(ProjectId(1))));
    assert!(row.animated);
    assert_eq!((row.spans[0].tone, row.spans[0].bold), (Tone::Warn, true));
    let spin = row
        .spans
        .iter()
        .find(|s| s.text.contains('⠸'))
        .expect("a spinner");
    assert_eq!(spin.tone, Tone::Ok);
    let hint = row.spans.last().expect("spans");
    assert_eq!(
        (hint.text.trim(), hint.tone, hint.bold),
        ("rename?", Tone::Dim, false)
    );
    // The stall's day count changes at local midnight.
    assert_eq!(
        row.changes_at,
        Some(moa_core::time::start_of_next_day(ctx.today, &ctx.tz))
    );

    // Nothing waits on you: `▸`, a heading's look; a zero count is left out; nothing stalled
    // says nothing; no spinner, no hint.
    let row = line_with(&lines, "Harbor");
    assert_eq!(row.text(), "▸ Harbor           1 on you");
    assert!(!row.animated);
    assert_eq!((row.spans[0].tone, row.spans[0].bold), (Tone::Group, true));
    // Steps count as tasks.
    assert_eq!(
        line_with(&lines, "Kite").text(),
        "▸ Kite             5 on you · 1 waiting · 11d stalled"
    );
    // Only what's on someone else: a heading's tone, and never stalled.
    let row = line_with(&lines, "▸ -");
    assert_eq!(row.text(), "▸ -                1 waiting");
    assert_eq!(row.spans[0].tone, Tone::Head);
    assert_eq!(row.item, Some(Item::NoProject));

    // Two agents, and an opened project's `▾`.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 1, |row| row["who"] = serde_json::json!("agent"));
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(1))], 80);
    assert!(
        line_with(&lines, "Lantern")
            .text()
            .starts_with("! Lantern ⠸        1 on you · 2 agents · 1 waiting · 17d stalled"),
        "{}",
        debug_lines(&lines)
    );
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(2))], 80);
    assert!(line_with(&lines, "Kite").text().starts_with("▾ Kite "));
}

#[test]
fn needs_you_first_then_most_stuck_then_the_rest() {
    let (data, ctx) = coached();
    let names = |lines: &[Line]| -> Vec<String> {
        project_rows(lines)
            .iter()
            .map(|r| r.split_whitespace().nth(1).unwrap_or_default().to_string())
            .collect()
    };
    // Lantern has a session waiting on you; Kite's 11 stalled days beat Harbor's P0, which
    // today's order puts first; then the rest in today's order: Harbor, then `-`, whose
    // task is on someone else and never stalls.
    assert_eq!(
        names(&plan(&data, &ctx, 80)),
        ["Lantern", "Kite", "Harbor", "-"]
    );

    // On you, `-`'s task stalled 14 days beats Kite's 11.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 8, |row| row["who"] = serde_json::json!("you"));
    assert_eq!(
        names(&plan(&data, &ctx, 80)),
        ["Lantern", "-", "Kite", "Harbor"]
    );

    // As stalled as Kite, an agent's task comes after Kite's task on you.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 8, |row| {
        row["who"] = serde_json::json!("agent");
        row["moved_at"] = serde_json::json!(local(&ctx, date(2026, 11, 2), 9, 0));
    });
    assert_eq!(
        names(&plan(&data, &ctx, 80)),
        ["Lantern", "Kite", "-", "Harbor"]
    );

    // A waiting session beats any stall: Kite stalled 43 days still follows Lantern.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 4, |row| {
        row["moved_at"] = serde_json::json!(local(&ctx, date(2026, 10, 1), 9, 0));
    });
    assert_eq!(
        names(&plan(&data, &ctx, 80)),
        ["Lantern", "Kite", "Harbor", "-"]
    );

    // A row from an older daemon, its last move unknown (0), isn't stalled.
    let (mut data, ctx) = coached();
    for id in [4, 5, 6, 9, 10, 11] {
        reshape_task(&mut data, id, |row| row["moved_at"] = serde_json::json!(0));
    }
    let lines = plan(&data, &ctx, 80);
    assert_eq!(
        line_with(&lines, "Kite").text(),
        "▸ Kite             5 on you · 1 waiting"
    );
}

#[test]
fn projects_sort_needs_you_first_then_priority_then_you_tasks_then_due_then_name() {
    // Nothing stalled: today's order. Lantern has a session waiting on you; Kite a P1 task
    // on you; `-` neither.
    let (mut data, ctx) = lantern();
    nothing_stalled(&mut data, &ctx);
    let lines = plan(&data, &ctx, 80);
    let rows = project_rows(&lines);
    assert_eq!(
        rows,
        [
            "! Lantern ⠸        2 on you · 1 agent · 1 waiting",
            "▸ Kite             2 on you · 1 waiting",
            "▸ -                1 waiting",
        ],
        "{}",
        debug_lines(&lines)
    );
    // A row stands out as a group when something is on you.
    let kite = &line_with(&lines, "Kite").spans[0];
    assert_eq!((kite.tone, kite.bold), (Tone::Group, true));
    assert_eq!(line_with(&lines, "▸ -").spans[0].tone, Tone::Head);
    // The rows follow the date and a blank line.
    assert_eq!(lines[1].text(), "");
    assert!(lines[2].text().contains("Lantern"));

    // Two projects alike but for their names: by name.
    let (mut data, ctx) = lantern();
    nothing_stalled(&mut data, &ctx);
    for id in [4, 5, 6] {
        reshape_task(&mut data, id, |row| {
            row["project_id"] = serde_json::json!(3);
            row["status"] = serde_json::json!("todo");
            row["who"] = serde_json::json!("you");
            row["priority"] = serde_json::Value::Null;
            row["due"] = serde_json::Value::Null;
        });
    }
    reshape_task(&mut data, 8, |row| {
        row["project_id"] = serde_json::json!(2);
        row["who"] = serde_json::json!("you");
    });
    let names: Vec<String> = project_rows(&plan(&data, &ctx, 80))
        .iter()
        .map(|r| r.split_whitespace().nth(1).unwrap_or_default().to_string())
        .collect();
    assert_eq!(names, ["Lantern", "Harbor", "Kite"]);

    let lines = plan(&data, &ctx, 80);
    assert!(!texts(&lines).iter().any(|l| l.contains("no open tasks")));
    let (data, ctx) = lantern();
    let lines = plan(&data, &ctx, 80);
    let quiet = line_with(&lines, "no open tasks:");
    assert_eq!(quiet.text(), "no open tasks: Harbor");
    assert_eq!(quiet.spans[0].tone, Tone::Dim);
    // Which projects count as recent changes with the day.
    assert_eq!(
        quiet.changes_at,
        Some(moa_core::time::start_of_next_day(ctx.today, &ctx.tz))
    );
    assert!(
        !texts(&lines).iter().any(|l| l.contains("Beacon")),
        "an idea with no activity isn't listed"
    );
}

#[test]
fn paused_projects_are_hidden() {
    let (data, ctx) = coached();
    for lines in [plan(&data, &ctx, 80), open_plan(&data, &ctx, 80)] {
        assert!(
            !texts(&lines)
                .iter()
                .any(|l| l.contains("Dune") || l.contains("Rake the dune")),
            "{}",
            debug_lines(&lines)
        );
    }
    // Paused with nothing open, it isn't among the quiet ones either.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 13, |row| {
        row["status"] = serde_json::json!("done")
    });
    reshape_task(&mut data, 12, |row| {
        row["status"] = serde_json::json!("done")
    });
    let lines = plan(&data, &ctx, 80);
    assert_eq!(
        line_with(&lines, "no open tasks:").text(),
        "no open tasks: Harbor"
    );

    // Active again, it's back.
    let (mut data, ctx) = coached();
    reshape_project(&mut data, 5, |row| {
        row["status"] = serde_json::json!("active")
    });
    let lines = plan(&data, &ctx, 80);
    assert_eq!(
        line_with(&lines, "Dune").text(),
        "▸ Dune             1 on you · 11d stalled"
    );
}

#[test]
fn a_paused_project_with_a_session_waiting_still_shows() {
    // Right now beats stale: its row holds only its waiting session; its tasks stay hidden.
    let (mut data, ctx) = coached();
    reshape_project(&mut data, 1, |row| {
        row["status"] = serde_json::json!("paused")
    });
    let lines = plan(&data, &ctx, 80);
    let row = line_with(&lines, "Lantern");
    assert!(
        row.text().starts_with("! Lantern ⠸        1 on you  "),
        "{}",
        debug_lines(&lines)
    );
    assert!(row.text().ends_with("rename?"));
    assert_eq!(project_rows(&lines)[0], row.text(), "it needs you: first");
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(1))], 80);
    let lantern = at(&lines, "Lantern");
    assert_eq!(
        lines[lantern + 1].text(),
        "  ! Fix login: the session needs you"
    );
    assert!(lines[lantern + 2].text().starts_with("▸ Kite"));
    for title in ["Fix the login loop", "Write the README", "Wait for review"] {
        assert!(!texts(&lines).iter().any(|l| l.contains(title)), "{title}");
    }
}

/// Changes session `n`'s row as the daemon would publish it.
fn reshape_session(data: &mut Data, n: u8, f: impl FnOnce(&mut serde_json::Value)) {
    let mut row = serde_json::to_value(&data.sessions[&session(n)]).expect("a row");
    row["key"] = serde_json::json!(session(n).to_string());
    f(&mut row);
    data.upsert(Topic::Sessions, vec![row]);
}

#[test]
fn the_spinner_shows_for_any_working_session_in_the_project() {
    // Lantern's working session, linked to no task: by its project's id,
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 2, |row| {
        row["session_id"] = serde_json::Value::Null
    });
    let lines = plan(&data, &ctx, 80);
    assert!(
        line_with(&lines, "Lantern")
            .text()
            .starts_with("! Lantern ⠸ ")
    );
    // or by its project's name, as the grouping goes.
    reshape_session(&mut data, 2, |row| {
        row["project_id"] = serde_json::Value::Null
    });
    let lines = plan(&data, &ctx, 80);
    assert!(
        line_with(&lines, "Lantern")
            .text()
            .starts_with("! Lantern ⠸ ")
    );
    // Not working: no spinner.
    reshape_session(&mut data, 2, |row| {
        row["display_state"] = serde_json::json!("idle");
    });
    let lines = plan(&data, &ctx, 80);
    let row = line_with(&lines, "Lantern");
    assert!(!row.text().contains('⠸'), "{row:?}");
    assert!(row.text().starts_with("! Lantern          "), "{row:?}");
}

#[test]
fn an_agents_session_seen_lately_keeps_its_project_from_stalling() {
    // Harbor's only task is an agent's, moved 11 days ago, on Harbor's idle `Dev server`.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 12, |row| {
        row["who"] = serde_json::json!("agent");
        row["session_id"] = serde_json::json!(session(5));
        row["moved_at"] = serde_json::json!(local(&ctx, date(2026, 11, 2), 9, 0));
    });
    let harbor = |data: &mut Data, seen: UtcMs| {
        reshape_session(data, 5, |row| row["last_seen_at"] = serde_json::json!(seen));
        line_with(&plan(data, &ctx, 80), "Harbor").text()
    };
    // Its session seen yesterday: not stalled.
    let yesterday = local(&ctx, date(2026, 11, 12), 15, 0);
    assert_eq!(harbor(&mut data, yesterday), "▸ Harbor           1 agent");
    // Seen no later than the task moved: stalled from its own move.
    let before = local(&ctx, date(2026, 11, 1), 9, 0);
    assert_eq!(
        harbor(&mut data, before),
        "▸ Harbor           1 agent · 11d stalled"
    );
}

#[test]
fn expanded_shows_tasks_with_steps_under_their_parent() {
    let (data, ctx) = coached();
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(2))], 80);
    let kite = at(&lines, "Kite");
    let rows: Vec<String> = texts(&lines[kite + 1..kite + 7]);
    assert_eq!(
        rows,
        [
            "  • P1 Pick a cover",
            "  • Write the back-cover text for both the paperback and the e-book editions",
            "  • Print the book",
            "    • Choose a printer",
            "    • Send the files",
            "  ◷ Order copies  (someone else)",
        ],
        "{}",
        debug_lines(&lines)
    );
    assert_eq!(lines[kite + 4].item, Some(Item::Task(TaskId(10))));
    // The next project follows; the others stay collapsed.
    assert!(lines[kite + 7].text().starts_with("▸ Harbor"));
    assert!(
        !texts(&lines)
            .iter()
            .any(|l| l.contains("Fix the login loop"))
    );

    // An opened project's waiting session comes first, as today.
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(1))], 80);
    let lantern = at(&lines, "Lantern");
    assert_eq!(
        lines[lantern + 1].text(),
        "  ! Fix login: the session needs you"
    );
    // The tasks with no project open too.
    let lines = plan_with(&data, &ctx, &[Group::None], 80);
    let none = at(&lines, "▾ -");
    assert_eq!(
        lines[none + 1].text(),
        "  ◷ Renew the domain  (someone else)"
    );

    // A long step wraps under its own mark.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 10, |row| {
        row["title"] = serde_json::json!("Choose a printer that can bind both editions in one run");
    });
    let lines = plan_with(&data, &ctx, &[Group::Project(ProjectId(2))], 40);
    let step = at(&lines, "• Choose a printer");
    assert!(lines[step].text().starts_with("    • "));
    assert!(lines[step + 1].more);
    assert!(
        lines[step + 1].text().starts_with("      "),
        "{:?}",
        lines[step + 1]
    );
    for line in &lines {
        assert!(text::width(&line.text()) <= 40, "{line:?}");
    }
}

#[test]
fn a_step_without_its_parent_still_shows() {
    let kite = [Group::Project(ProjectId(2)), Group::Project(ProjectId(3))];
    // Its parent turned back into an idea, or done: the steps are normal rows.
    for status in ["idea", "done"] {
        let (mut data, ctx) = coached();
        reshape_task(&mut data, 9, |row| {
            row["status"] = serde_json::json!(status)
        });
        let lines = plan_with(&data, &ctx, &kite, 80);
        assert!(!texts(&lines).iter().any(|l| l.contains("Print the book")));
        assert_eq!(
            line_with(&lines, "Choose a printer").text(),
            "  • Choose a printer"
        );
        assert_eq!(
            line_with(&lines, "Send the files").text(),
            "  • Send the files"
        );
    }
    // In another project than its parent: a normal row there.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 10, |row| {
        row["project_id"] = serde_json::json!(3)
    });
    let lines = plan_with(&data, &ctx, &kite, 80);
    let harbor = at(&lines, "Harbor");
    let step = at(&lines, "Choose a printer");
    assert!(step > harbor, "{}", debug_lines(&lines));
    assert_eq!(lines[step].text(), "  • Choose a printer");
    assert_eq!(
        line_with(&lines, "Send the files").text(),
        "    • Send the files"
    );
    // A step under a step, or a loop of them, is never lost.
    let (mut data, ctx) = coached();
    reshape_task(&mut data, 11, |row| {
        row["parent_id"] = serde_json::json!(10)
    });
    reshape_task(&mut data, 9, |row| row["parent_id"] = serde_json::json!(9));
    let lines = plan_with(&data, &ctx, &kite, 80);
    for title in ["Print the book", "Choose a printer", "Send the files"] {
        assert_eq!(
            texts(&lines).iter().filter(|l| l.contains(title)).count(),
            1,
            "{title}: {}",
            debug_lines(&lines)
        );
    }
}

#[test]
fn a_narrow_row_drops_hint_then_stall_then_cuts_the_name() {
    let (data, ctx) = coached();
    let row = |width: u16| {
        let lines = plan(&data, &ctx, width);
        let lantern = Some(Item::Project(ProjectId(1)));
        let row = lines
            .iter()
            .find(|l| l.item == lantern)
            .expect("Lantern's row");
        row.text()
    };
    // The hint goes first,
    assert_eq!(
        row(64),
        "! Lantern ⠸        2 on you · 1 agent · 1 waiting · 17d stalled"
    );
    // its name's column shrinks before the stall goes,
    assert_eq!(
        row(56),
        "! Lantern ⠸ 2 on you · 1 agent · 1 waiting · 17d stalled"
    );
    // then the stall,
    assert_eq!(row(50), "! Lantern ⠸        2 on you · 1 agent · 1 waiting");
    // and last the name is cut,
    assert_eq!(row(40), "! Lant… ⠸ 2 on you · 1 agent · 1 waiting");
    // never below 4 cells: the counts' tail is cut instead.
    assert_eq!(row(30), "! Lan… ⠸ 2 on you · 1 agent…");

    // A long name at 40 columns: one line, no wider, the name cut.
    let (mut data, ctx) = coached();
    reshape_project(&mut data, 1, |row| {
        row["name"] = serde_json::json!("The lantern for the terminal");
    });
    let lines = plan(&data, &ctx, 40);
    let at_row = at(&lines, "The…");
    assert_eq!(
        lines[at_row].text(),
        "! The… ⠸ 2 on you · 1 agent · 1 waiting"
    );
    assert!(!lines[at_row + 1].more);
    for width in 0..=120u16 {
        for line in plan(&data, &ctx, width) {
            assert!(
                text::width(&line.text()) <= usize::from(width),
                "{width}: {line:?}"
            );
            assert!(!line.more, "{width}: a project row never wraps: {line:?}");
        }
    }
}

#[test]
fn task_rows_sort_and_mark() {
    let (data, ctx) = lantern();
    let lines = open_plan(&data, &ctx, 80);
    let waiting = at(&lines, "Fix login: the session needs you");
    let fix = at(&lines, "Fix the login loop");
    let readme = at(&lines, "Write the README");
    let review = at(&lines, "Wait for review");
    assert!(at(&lines, "Lantern ") < waiting && waiting < fix && fix < readme && readme < review);

    // The waiting session blinks, `!` first.
    let w = &lines[waiting];
    assert_eq!(w.text(), "  ! Fix login: the session needs you");
    assert_eq!((w.spans[0].tone, w.spans[0].bold), (Tone::Warn, true));
    assert_eq!(w.item, Some(Item::Session(session(1))));
    assert!(w.animated);

    // On today's list, P0, red whoever's move it is.
    let f = &lines[fix];
    assert_eq!(f.text(), "  ★ P0 Fix the login loop");
    assert_eq!((f.spans[0].tone, f.spans[0].bold), (Tone::P0, true));
    assert_eq!(f.item, Some(Item::Task(TaskId(1))));

    // Its session is working: the spinner.
    let r = &lines[readme];
    assert_eq!(r.text(), "  ⠸ Write the README  (agent working)");
    assert_eq!(r.spans[0].tone, Tone::Ok);
    assert!(r.animated);

    let v = &lines[review];
    assert_eq!(v.text(), "  ◷ Wait for review  (design team)");
    assert_eq!(v.spans[0].tone, Tone::Dim);

    // Kite: a P1 on you, then one on you without a priority, then one on someone else.
    let cover = at(&lines, "Pick a cover");
    let back = at(&lines, "Write the back-cover text");
    let copies = at(&lines, "Order copies");
    assert!(cover < back && back < copies);
    assert_eq!(lines[cover].text(), "  • P1 Pick a cover");
    assert_eq!(lines[cover].spans[0].tone, Tone::Text);
    assert_eq!(lines[copies].text(), "  ◷ Order copies  (someone else)");

    // An agent's task whose session isn't working is half done.
    let (mut data, ctx) = lantern();
    reshape_task(&mut data, 2, |row| {
        row["session_id"] = serde_json::Value::Null
    });
    let lines = open_plan(&data, &ctx, 80);
    assert_eq!(
        line_with(&lines, "Write the README").text(),
        "  ◐ Write the README  (agent)"
    );
}

#[test]
fn due_chips() {
    let (data, ctx) = lantern();
    let lines = open_plan(&data, &ctx, 80);
    let chip = |needle: &str| line_with(&lines, needle).chip.clone();
    assert_eq!(
        chip("Fix the login loop"),
        Some(Span::bold(" 1d overdue ", Tone::Late))
    );
    assert_eq!(
        chip("Write the README"),
        Some(Span::bold(" today ", Tone::Today))
    );
    assert_eq!(
        chip("Wait for review"),
        Some(Span::new("tomorrow", Tone::Soon))
    );
    assert_eq!(chip("Pick a cover"), Some(Span::new("Tue", Tone::Soon)));
    assert_eq!(chip("Order copies"), Some(Span::new("3 Dec", Tone::Dim)));
    assert_eq!(chip("Write the back-cover"), None);
    // The day's end changes every chip.
    let midnight = moa_core::time::start_of_next_day(ctx.today, &ctx.tz);
    assert_eq!(line_with(&lines, "Pick a cover").changes_at, Some(midnight));
}

#[test]
fn a_narrow_plan_puts_the_date_in_the_text() {
    let (data, ctx) = lantern();
    let lines = open_plan(&data, &ctx, 30);
    let fix = at(&lines, "Fix the login loop");
    assert_eq!(lines[fix].text(), "  ★ P0 Fix the login loop");
    assert_eq!(lines[fix + 1].text(), "    (1d overdue)");
    assert!(lines[fix + 1].more);
    for line in &lines[fix..=fix + 1] {
        assert_eq!(line.spans[0].tone, Tone::Warn, "{line:?}");
        assert_eq!(line.chip, None);
    }
    // Today stands out too; a later date keeps its column.
    let readme = at(&lines, "Write the README");
    assert_eq!(lines[readme].chip, Some(Span::bold(" today ", Tone::Today)));
    assert!(line_with(&lines, "Pick a cover").chip.is_some());
}

#[test]
fn long_titles_wrap_under_their_mark() {
    let (data, ctx) = lantern();
    let lines = open_plan(&data, &ctx, 40);
    let first = at(&lines, "• Write the back-cover");
    assert!(lines[first].selectable());
    let more: Vec<&Line> = lines[first + 1..].iter().take_while(|l| l.more).collect();
    assert!(more.len() >= 2, "{}", debug_lines(&lines));
    for line in &more {
        assert!(line.text().starts_with("    "), "{line:?}");
        assert!(!line.text().starts_with("     "), "{line:?}");
        assert_eq!(line.item, None);
    }
    let whole: Vec<String> = std::iter::once(&lines[first])
        .chain(more.iter().copied())
        .map(|l| l.text().chars().skip(4).collect::<String>())
        .collect();
    assert_eq!(
        whole.join(" "),
        "Write the back-cover text for both the paperback and the e-book editions"
    );
    // A line with a chip wraps short of it.
    for width in [10u16, 30, 40, 80, 200] {
        for line in open_plan(&data, &ctx, width) {
            let chip = line.chip.as_ref().map_or(0, |c| text::width(&c.text) + 1);
            assert!(
                text::width(&line.text()) + chip <= usize::from(width),
                "{width}: {line:?}"
            );
        }
    }
}

#[test]
fn done_today_counts_by_local_day() {
    let (mut data, ctx) = lantern();
    assert_eq!(
        plan(&data, &ctx, 80)[0].text(),
        "Fri 13 Nov · ✓ 1 done today"
    );
    let head = &plan(&data, &ctx, 80)[0];
    assert_eq!((head.spans[0].tone, head.spans[0].bold), (Tone::Head, true));
    assert_eq!(
        head.changes_at,
        Some(moa_core::time::start_of_next_day(ctx.today, &ctx.tz))
    );

    // 23:30 yesterday in New York is already today in UTC.
    let late = local(&ctx, date(2026, 11, 12), 23, 30);
    reshape_task(&mut data, 7, |row| row["done_at"] = serde_json::json!(late));
    assert_eq!(plan(&data, &ctx, 80)[0].text(), "Fri 13 Nov");

    let early = local(&ctx, date(2026, 11, 13), 0, 10);
    reshape_task(&mut data, 7, |row| {
        row["done_at"] = serde_json::json!(early)
    });
    assert_eq!(
        plan(&data, &ctx, 80)[0].text(),
        "Fri 13 Nov · ✓ 1 done today"
    );

    // Done, not dropped.
    reshape_task(&mut data, 7, |row| {
        row["status"] = serde_json::json!("dropped")
    });
    assert_eq!(plan(&data, &ctx, 80)[0].text(), "Fri 13 Nov");
}

#[test]
fn an_empty_plan_says_so() {
    let (_, ctx) = lantern();
    let lines = plan(&Data::default(), &ctx, 80);
    assert_eq!(
        texts(&lines),
        vec![
            "Fri 13 Nov",
            "  nothing tracked yet: moa fills this in as sessions report",
        ]
    );
    assert_eq!(lines[1].spans[0].tone, Tone::Dim);
    assert!(lines.iter().all(|l| l.item.is_none()));
}

#[test]
fn no_width_or_title_breaks_a_plan_line() {
    let (mut data, ctx) = lantern();
    reshape_task(&mut data, 1, |row| {
        row["title"] = serde_json::json!("a\u{1b}[31mred\ttitle 👨‍👩‍👧");
    });
    reshape_task(&mut data, 3, |row| {
        row["blocked_on"] = serde_json::json!("the\nteam");
    });
    for width in [0, 1, 5, 10, 16, 21, 22, 30, 80, 200] {
        for line in open_plan(&data, &ctx, width) {
            assert!(!line.text().chars().any(char::is_control), "{line:?}");
            assert!(!line.text().contains('\u{200D}'), "{line:?}");
        }
    }
}

// ---------- the panel's keys ----------

const SIZE: Size = Size { w: 80, h: 30 };

struct T {
    panel: Panel,
    data: Data,
    ctx: Ctx,
}

impl T {
    /// A plan panel as it opens, every group collapsed, with `item` selected.
    fn closed(item: Item) -> T {
        let (data, ctx) = lantern();
        let mut panel = Panel::new(View::Plan);
        // The big picture is the second face of the plan panel.
        panel.ui_mut().face = Face::Big;
        let mut t = T { panel, data, ctx };
        t.pick(&item);
        t
    }

    /// A plan panel with every group opened by its row's `→`, and `item` selected.
    fn on(item: Item) -> T {
        let mut t = T::closed(Item::Project(ProjectId(1)));
        let ids: Vec<ProjectId> = t.data.projects.keys().copied().collect();
        let rows = ids.into_iter().map(Item::Project).chain([Item::NoProject]);
        for row in rows {
            t.panel.screen(&t.data, &t.ctx, SIZE);
            if t.panel.select(&row) {
                assert!(t.key(Key::Right).is_empty());
            }
        }
        t.pick(&item);
        t
    }

    /// Selects `item` on the screen as it is now.
    fn pick(&mut self, item: &Item) {
        self.panel.screen(&self.data, &self.ctx, SIZE);
        assert!(self.panel.select(item), "{item:?} isn't listed");
    }

    /// Whether the screen lists `item`.
    fn listed(&mut self, item: &Item) -> bool {
        let screen = self.panel.screen(&self.data, &self.ctx, SIZE);
        screen
            .body
            .iter()
            .any(|(l, _)| l.item.as_ref() == Some(item))
    }

    /// The selected item, once the screen is drawn again.
    fn selected(&mut self) -> Option<Item> {
        self.panel.screen(&self.data, &self.ctx, SIZE);
        self.panel.selected().cloned()
    }

    fn key(&mut self, k: Key) -> Vec<Out> {
        self.panel.key(k, &self.data, &self.ctx, SIZE)
    }

    fn char(&mut self, c: char) -> Vec<Out> {
        self.key(Key::Char(c))
    }

    fn answer(&mut self, text: &str) -> Vec<Out> {
        let mut out = self.key(Key::Ctrl('u'));
        for c in text.chars() {
            out.extend(self.char(c));
        }
        out.extend(self.key(Key::Enter));
        out
    }

    fn footer(&mut self) -> String {
        self.panel.screen(&self.data, &self.ctx, SIZE).footer.text
    }
}

fn task(id: i64) -> Item {
    Item::Task(TaskId(id))
}

fn send(op: Op) -> Vec<Out> {
    vec![Out::Send(op)]
}

fn set_status(id: i64, status: &str) -> Vec<Out> {
    send(Op::TaskSet(TaskSet {
        id,
        status: Some(status.to_string()),
        ..TaskSet::default()
    }))
}

#[test]
fn d_and_x_set_the_tasks_status() {
    let mut t = T::on(task(1));
    assert_eq!(t.char('d'), set_status(1, "done"));
    assert_eq!(t.char('x'), set_status(1, "dropped"));
    // Not on a session row.
    let mut t = T::on(Item::Session(session(1)));
    assert!(t.char('d').is_empty());
}

#[test]
fn enter_jumps_to_the_tasks_session_or_says_none() {
    let mut t = T::on(task(2));
    assert_eq!(
        t.key(Key::Enter),
        send(Op::SessionFocus {
            q: session(2).to_string()
        })
    );
    let mut t = T::on(task(1));
    assert!(t.key(Key::Enter).is_empty());
    assert_eq!(t.footer(), "no session linked to this task");
    // A waiting session's row jumps to it.
    let mut t = T::on(Item::Session(session(1)));
    assert_eq!(
        t.key(Key::Enter),
        send(Op::SessionFocus {
            q: session(1).to_string()
        })
    );
}

#[test]
fn session_row_keys_in_the_plan() {
    let mut t = T::on(Item::Session(session(1)));
    assert_eq!(
        t.char('a'),
        send(Op::SessionArchive {
            qs: vec![session(1).to_string()]
        })
    );
    // In the big picture `x` only drops tasks.
    assert!(t.char('x').is_empty());
    assert_eq!(t.footer(), moa_view::keys::hint(View::Plan, false));

    let open = |account: Option<&str>| {
        send(Op::SessionOpen {
            path: PathBuf::from("/h/private/kite"),
            account: account.map(str::to_string),
            title: None,
            group: None,
            prompt: None,
            bg: false,
        })
    };
    let mut t = T::on(task(4));
    assert_eq!(t.char('n'), open(None));

    let mut t = T::on(task(4));
    assert!(t.char('N').is_empty());
    assert_eq!(t.footer(), "account (acct-a / acct-b): acct-a");
    assert_eq!(t.answer("acct-b"), open(Some("acct-b")));

    // A session row opens in its project's folder too.
    let mut t = T::on(Item::Session(session(1)));
    let Out::Send(Op::SessionOpen { path, .. }) = &t.char('n')[0] else {
        panic!("no open");
    };
    assert_eq!(path, &PathBuf::from("/h/private/lantern"));

    // The task with no project, under `-`.
    let mut t = T::on(task(8));
    assert!(t.char('n').is_empty());
    assert_eq!(t.footer(), "this row has no project");
    let mut t = T::on(task(8));
    assert!(t.char('N').is_empty());
    assert_eq!(t.footer(), "this row has no project");

    // V7's folder check holds.
    let mut t = T::on(task(4));
    t.ctx.is_dir = |_| false;
    assert!(t.char('n').is_empty());
    assert_eq!(t.footer(), "no folder ~/private/kite");
}

fn shelve(name: &str) -> Vec<Out> {
    send(Op::ProjectSet {
        name: name.to_string(),
        status: Some("paused".to_string()),
        look: None,
        hint: None,
    })
}

#[test]
fn right_and_l_expand_left_and_h_collapse() {
    let kite = Item::Project(ProjectId(2));
    let mut t = T::closed(kite.clone());
    assert!(!t.listed(&task(4)));
    assert!(t.key(Key::Right).is_empty());
    assert!(t.listed(&task(4)));
    assert!(t.key(Key::Left).is_empty());
    assert!(!t.listed(&task(4)));
    assert_eq!(t.selected(), Some(kite.clone()));
    assert!(t.char('l').is_empty());
    assert!(t.listed(&task(4)));
    // `→` on an opened group's row leaves it open.
    t.pick(&task(4));
    assert!(t.key(Key::Right).is_empty());
    assert!(t.listed(&task(4)));
    assert_eq!(t.selected(), Some(task(4)));
    // `h` on a task's row closes its group, and the selection moves to the group's row.
    assert!(t.char('h').is_empty());
    assert!(!t.listed(&task(4)));
    assert_eq!(t.selected(), Some(kite));
    // A session's row closes its project's group.
    let mut t = T::on(Item::Session(session(1)));
    t.key(Key::Left);
    assert!(!t.listed(&task(1)));
    assert_eq!(t.selected(), Some(Item::Project(ProjectId(1))));
    // The tasks with no project open and close as one group too.
    let mut t = T::closed(Item::NoProject);
    t.char('l');
    assert!(t.listed(&task(8)));
    t.pick(&task(8));
    t.char('h');
    assert!(!t.listed(&task(8)));
    assert_eq!(t.selected(), Some(Item::NoProject));
}

#[test]
fn enter_toggles_a_project_row() {
    let lantern = Item::Project(ProjectId(1));
    let mut t = T::closed(lantern.clone());
    assert!(t.key(Key::Enter).is_empty());
    assert!(t.listed(&task(1)));
    assert_eq!(t.selected(), Some(lantern.clone()));
    assert!(t.key(Key::Enter).is_empty());
    assert!(!t.listed(&task(1)));
    assert_eq!(t.selected(), Some(lantern));
    // The no-project row too.
    let mut t = T::closed(Item::NoProject);
    assert!(t.key(Key::Enter).is_empty());
    assert!(t.listed(&task(8)));
    assert!(t.key(Key::Enter).is_empty());
    assert!(!t.listed(&task(8)));
    // The projects view's own opened rows are another set.
    assert!(t.panel.ui_mut().expanded.is_empty());
}

#[test]
fn s_asks_then_shelves_the_rows_project() {
    // From a task's row, its project's name.
    let mut t = T::on(task(4));
    assert!(t.char('s').is_empty());
    assert_eq!(t.footer(), "shelve Kite? y/N");
    assert_eq!(t.char('y'), shelve("Kite"));
    // Any key but `y` answers no.
    let mut t = T::on(task(4));
    t.char('s');
    assert!(t.char('n').is_empty());
    assert_eq!(t.footer(), moa_view::keys::hint(View::Plan, false));
    assert!(t.char('y').is_empty(), "the question is gone");
    // From the project's own row, and from a session's.
    let mut t = T::closed(Item::Project(ProjectId(1)));
    t.char('s');
    assert_eq!(t.footer(), "shelve Lantern? y/N");
    assert_eq!(t.char('y'), shelve("Lantern"));
    let mut t = T::on(Item::Session(session(1)));
    t.char('s');
    assert_eq!(t.char('y'), shelve("Lantern"));
}

#[test]
fn s_on_the_no_project_group_says_so() {
    for item in [Item::NoProject, task(8)] {
        let mut t = T::on(item);
        assert!(t.char('s').is_empty());
        assert_eq!(t.footer(), "no project to shelve");
        assert!(t.char('y').is_empty());
    }
}

#[test]
fn s_on_a_shelved_project_says_so() {
    // Listed only for its waiting session: shelving it again would send nothing new.
    let mut t = T::closed(Item::Project(ProjectId(1)));
    reshape_project(&mut t.data, 1, |row| {
        row["status"] = serde_json::json!("paused")
    });
    assert!(t.listed(&Item::Project(ProjectId(1))));
    assert!(t.char('s').is_empty());
    assert_eq!(t.footer(), "Lantern is already shelved");
    assert!(t.char('y').is_empty());
}

#[test]
fn a_shelved_project_leaves_and_selection_moves_on() {
    let mut t = T::closed(Item::Project(ProjectId(2)));
    assert_eq!(t.char('s'), []);
    assert_eq!(t.char('y'), shelve("Kite"));
    // moa pauses it: its row leaves, and the row after it is selected.
    reshape_project(&mut t.data, 2, |row| {
        row["status"] = serde_json::json!("paused")
    });
    assert!(!t.listed(&Item::Project(ProjectId(2))));
    assert_eq!(t.selected(), Some(Item::NoProject));

    // The last task of the no-project group done: the group leaves, and the row before it,
    // Kite's last (its waiting task), is selected.
    let mut t = T::on(task(8));
    reshape_task(&mut t.data, 8, |row| {
        row["status"] = serde_json::json!("done")
    });
    assert!(!t.listed(&task(8)));
    assert!(!t.listed(&Item::NoProject));
    assert_eq!(t.selected(), Some(task(5)));
}

#[test]
fn the_hint_shows_the_new_keys() {
    let mut t = T::closed(Item::Project(ProjectId(1)));
    assert_eq!(
        t.footer(),
        "⏎/click open · ←→ fold · s shelve · d done · x drop · a archive · n/N new · tab today"
    );
    // The picture's plan tab: its arrows switch tabs, so they aren't named.
    let (data, ctx) = lantern();
    let mut panel = Panel::new(View::Picture);
    let footer = panel.screen(&data, &ctx, SIZE).footer.text;
    assert_eq!(
        footer,
        "1-6/tab · ⏎ open · s shelve · d done · x drop · a archive · n/N new · q quit"
    );
}
