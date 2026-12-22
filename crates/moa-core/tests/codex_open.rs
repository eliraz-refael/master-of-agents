//! A Codex account opens sessions from every place a Claude one does: `open`, the picker,
//! `send new` and the worktree popup. The tab starts Codex with its tracking hooks on the
//! command line, and the session is not started yet until its first event.

mod common;

use moa_core::change::Change;
use moa_core::codex::MOA_RULES;
use moa_core::effect::Effect;
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{Activity, AgentKind, Lifecycle};
use moa_core::op::{Op, TaskAdd};
use moa_core::state::{EventWhat, State};
use moa_testkit::brain::TypicalBrain;

use common::codex::{
    FLAGS, lantern, open_with, read_rules, rules_hold, rules_unreadable, world_with, writes,
};
use common::*;

const NO_LAUNCHER: &str = "can't find codex for acct-n: set its launcher in moa.toml";

fn world_opening(account: &str) -> (TypicalBrain, State) {
    world_with(account, |_| {})
}

fn world() -> (TypicalBrain, State) {
    world_opening("acct-a")
}

#[test]
fn a_codex_open_sends_codex_with_its_flags() {
    let (b, mut st) = world();
    let fx = send(
        &b,
        &mut st,
        1,
        open_with(&lantern(&b), Some("acct-c"), None),
    );
    let (id, cmds) = the_open(&fx);
    let home = b.home.display();
    assert_eq!(cmds.len(), 1);
    assert_eq!(
        cmds[0].line(),
        format!(
            "new-window -d -P -F 'P #{{pane_id}} #{{pane_pid}}' -n lantern -c {home}/private/lantern \
             -t =moa: -e CODEX_HOME={home}/.codex-c -e MOA_SESSION={id} -e MOA_BRAIN=default \
             /opt/codex -C {home}/private/lantern {FLAGS}"
        )
    );
    let line = cmds[0].line();
    for absent in ["--name", "--session-id", "--plugin-dir", "env -u"] {
        assert!(!line.contains(absent), "{line}");
    }
    assert_eq!(cmds[0].check(), Ok(()));
}

#[test]
fn a_codex_session_has_no_conversation_and_isnt_started_yet() {
    let (b, mut st) = world();
    let path = lantern(&b);
    let fx = send(&b, &mut st, 1, open_with(&path, Some("acct-c"), None));
    let (id, _) = the_open(&fx);
    let saved = changes(&fx);
    assert!(
        !saved.iter().any(|c| matches!(c, Change::Conversation(_))),
        "{saved:?}"
    );
    let Change::Session(s) = saved[0] else {
        panic!("{saved:?}")
    };
    let now = b.now().wall;
    assert_eq!(s.agent_kind, AgentKind::Codex);
    assert_eq!(s.account.as_deref(), Some("acct-c"));
    assert_eq!(
        (
            s.lifecycle,
            s.activity,
            s.activity_at,
            s.activity_why.as_deref()
        ),
        (
            Lifecycle::Live,
            Activity::Idle,
            Some(now),
            Some("not started yet")
        )
    );
    assert_eq!((s.created_at, s.last_seen_at), (now, Some(now)));
    let rows: Vec<_> = saved
        .iter()
        .filter_map(|c| match c {
            Change::Activity(a) => Some(a.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["opened lantern with acct-c"]);
    assert_eq!(st.conversations_of(id).count(), 0);
    let shown = display_state(st.session(id).unwrap(), b.now().wall);
    assert_eq!(shown, (DisplayState::Idle, "not started yet".to_string()));
    assert!(
        st.session_events().all(|e| e.what != EventWhat::NeedsYou),
        "a new Codex tab needs nothing"
    );
}

#[test]
fn codex_home_is_set_even_for_codexs_default_store() {
    let (b, mut st) = world();
    let fx = send(
        &b,
        &mut st,
        1,
        open_with(&lantern(&b), Some("acct-h"), None),
    );
    let (_, cmds) = the_open(&fx);
    let line = cmds[0].line();
    let home = b.home.display();
    assert!(
        line.contains(&format!("-e CODEX_HOME={home}/.codex ")),
        "{line}"
    );
    assert!(!line.contains("/usr/bin/env -u"), "{line}");
}

#[test]
fn a_first_prompt_rides_after_dashdash() {
    let (b, mut st) = world();
    let with = send(
        &b,
        &mut st,
        1,
        open_with(&lantern(&b), Some("acct-c"), Some("tidy the notes")),
    );
    let line = the_open(&with).1[0].line();
    assert!(
        line.ends_with(&format!("{FLAGS} -- 'tidy the notes'")),
        "{line}"
    );
    let (b, mut st) = world();
    let empty = send(
        &b,
        &mut st,
        1,
        open_with(&lantern(&b), Some("acct-c"), Some("")),
    );
    let line = the_open(&empty).1[0].line();
    assert!(
        line.ends_with("check_for_update_on_startup=false"),
        "{line}"
    );
}

/// A task of project `project`, added by its name.
fn add_task(b: &TypicalBrain, st: &mut State, project: &str, title: &str) -> i64 {
    let add = Op::TaskAdd(TaskAdd {
        project: project.into(),
        title: title.into(),
        ..TaskAdd::default()
    });
    let fx = send(b, st, 9, add);
    assert!(matches!(replies(&fx).as_slice(), [(_, Ok(_))]), "{fx:?}");
    st.tasks().find(|t| t.title == title).unwrap().id.0
}

fn send_new(text: &str, task: i64) -> Op {
    Op::Send {
        session: "new".into(),
        text: text.into(),
        task: Some(task),
    }
}

#[test]
fn a_codex_account_without_a_launcher_names_codex() {
    let (b, mut st) = world();
    assert_eq!(
        refused(&b, &mut st, open_with(&lantern(&b), Some("acct-n"), None)),
        NO_LAUNCHER
    );
    let op = Op::WorktreeAccounts {
        folder: lantern(&b),
    };
    let fx = send(&b, &mut st, 1, op);
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("{answers:?}")
    };
    let listed: Vec<&str> = done.data["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(!listed.contains(&"acct-n"), "{listed:?}");

    let (b, mut st) = world_opening("acct-n");
    let task = add_task(&b, &mut st, "Lantern", "Solder the board");
    assert_eq!(refused(&b, &mut st, send_new("go", task)), NO_LAUNCHER);
}

#[test]
fn a_codex_open_account_opens_codex_from_the_picker_and_send_new() {
    let (b, mut st) = world_opening("acct-c");
    let fx = send(&b, &mut st, 1, open_with(&lantern(&b), None, None));
    let (_, cmds) = the_open(&fx);
    assert!(
        cmds[0].line().contains(" /opt/codex -C "),
        "{}",
        cmds[0].line()
    );

    let (b, mut st) = world_opening("acct-c");
    let dir = b.home.join("private/kiln");
    let add = Op::ProjectAdd {
        name: "Kiln".into(),
        path: dir,
        summary: None,
    };
    let fx = send(&b, &mut st, 9, add);
    assert!(matches!(replies(&fx).as_slice(), [(_, Ok(_))]), "{fx:?}");
    let task = add_task(&b, &mut st, "Kiln", "Fire the test tiles");
    let fx = send(&b, &mut st, 1, send_new("check the import", task));
    let (_, cmds) = the_open(&fx);
    let line = cmds[0].line();
    assert!(line.contains(" /opt/codex -C "), "{line}");
    assert!(line.ends_with("-- 'check the import'"), "{line}");
}

#[test]
fn the_worktree_popup_lists_codex_accounts() {
    let (b, mut st) = world();
    let op = Op::WorktreeAccounts {
        folder: lantern(&b),
    };
    let fx = send(&b, &mut st, 1, op);
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("{answers:?}")
    };
    assert_eq!(done.data["pick"], "acct-a");
    assert_eq!(
        done.data["accounts"],
        serde_json::json!(["acct-a", "acct-c", "acct-h"])
    );
}

/// A world on `account` whose rules file reads as `rules_hold` / `rules_unreadable` set.
fn world_reading(account: &str) -> (TypicalBrain, State) {
    world_with(account, |d| d.read_text = read_rules)
}

fn open_lantern(b: &TypicalBrain, st: &mut State, account: &str) -> Vec<Effect> {
    send(b, st, 1, open_with(&lantern(b), Some(account), None))
}

#[test]
fn a_codex_launch_writes_moas_rules_first() {
    rules_hold(None);
    let (b, mut st) = world_reading("acct-a");
    let fx = open_lantern(&b, &mut st, "acct-c");
    let home = b.home.display();
    let wrote = writes(&fx);
    assert_eq!(wrote.len(), 1, "{fx:?}");
    let (path, text, at) = wrote[0];
    assert_eq!(
        path.display().to_string(),
        format!("{home}/.codex-c/rules/moa.rules")
    );
    assert_eq!(text, MOA_RULES);
    let window = fx
        .iter()
        .position(|e| matches!(e, Effect::Tmux { token: Some(_), .. }))
        .unwrap();
    assert!(at < window, "{fx:?}");
}

#[test]
fn rules_already_there_are_not_written_again() {
    rules_hold(Some(MOA_RULES));
    let (b, mut st) = world_reading("acct-a");
    let fx = open_lantern(&b, &mut st, "acct-c");
    assert!(writes(&fx).is_empty(), "{fx:?}");
    the_open(&fx);
}

#[test]
fn older_rules_are_rewritten() {
    rules_hold(Some(
        "prefix_rule(pattern=[\"moactl\", \"peers\"], decision=\"allow\")\n",
    ));
    let (b, mut st) = world_reading("acct-a");
    let fx = open_lantern(&b, &mut st, "acct-c");
    let wrote = writes(&fx);
    assert_eq!(wrote.len(), 1, "{fx:?}");
    assert_eq!(wrote[0].1, MOA_RULES);
}

#[test]
fn rules_that_cant_be_read_are_written() {
    rules_unreadable();
    let (b, mut st) = world_reading("acct-a");
    let fx = open_lantern(&b, &mut st, "acct-c");
    assert_eq!(writes(&fx).len(), 1, "{fx:?}");
    let (_, cmds) = the_open(&fx);
    assert_eq!(cmds.len(), 1);
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))), "{fx:?}");
}

#[test]
fn a_claude_launch_writes_no_rules() {
    rules_hold(None);
    let (b, mut st) = world_reading("acct-a");
    let fx = open_lantern(&b, &mut st, "acct-a");
    assert!(writes(&fx).is_empty(), "{fx:?}");
    the_open(&fx);
}
