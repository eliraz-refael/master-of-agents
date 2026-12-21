//! A Codex account opens sessions from every place a Claude one does: `open`, the picker,
//! `send new` and the worktree popup. The tab starts Codex with its tracking hooks on the
//! command line, and the session is not started yet until its first event.

mod common;

use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, handle_checked};
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, Lifecycle, Location, Session, SessionId,
};
use moa_core::op::{Op, TaskAdd};
use moa_core::state::{Deps, EventWhat, State};
use moa_testkit::brain::TypicalBrain;

use common::*;

const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"

[accounts.acct-h]
kind = "codex"
store = "~/.codex"
launcher = "/opt/codex"

[accounts.acct-n]
kind = "codex"
store = "~/.codex-n"
"#;

const MOA_EXE: &str = "/opt/moa/bin/moa";
const NO_LAUNCHER: &str = "can't find codex for acct-n: set its launcher in moa.toml";
const IDLE_ID: &str = "01b00000-0000-7000-8000-000000000001";
const C1: &str = "01b0c000-0000-7000-8000-000000000001";

/// [`TOML`] with `open_account` set to `account` and Codex's flags in the deps, linked.
fn world_opening(account: &str) -> (TypicalBrain, State) {
    let toml = TOML.replace(
        "open_account = \"acct-a\"",
        &format!("open_account = \"{account}\""),
    );
    let b = TypicalBrain::new();
    let deps = Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        codex_flags: moa_agents::codex::launch_flags(Path::new(MOA_EXE)),
        ..Deps::default()
    };
    let snapshot = b.snapshot();
    let mut st = loaded_with(&b, &toml, deps, snapshot);
    link_up(&b, &mut st);
    (b, st)
}

fn world() -> (TypicalBrain, State) {
    world_opening("acct-a")
}

fn lantern(b: &TypicalBrain) -> PathBuf {
    b.home.join("private/lantern")
}

fn open_with(path: &Path, account: Option<&str>, prompt: Option<&str>) -> Op {
    Op::SessionOpen {
        path: path.to_path_buf(),
        account: account.map(String::from),
        title: None,
        group: None,
        prompt: prompt.map(String::from),
        bg: false,
    }
}

fn refused(b: &TypicalBrain, st: &mut State, op: Op) -> String {
    let fx = send(b, st, 1, op);
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Tmux { token: Some(_), .. })),
        "{fx:?}"
    );
    match replies(&fx).as_slice() {
        [(_, Err(e))] => e.0.clone(),
        other => panic!("one refusal, got {other:?}"),
    }
}

/// The hook flags of a Codex launch, written out: one `-c` per event, each hook's command
/// the quoted moa program and `hook codex`.
const FLAGS: &str = "--no-daemon --no-alt-screen --dangerously-bypass-hook-trust \
    -c 'hooks.SessionStart=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",timeout=5}]}]' \
    -c 'hooks.UserPromptSubmit=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PermissionRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PreToolUse=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PostToolUse=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PreModelRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.PostModelRequest=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.Stop=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",async=true}]}]' \
    -c 'hooks.Interrupt=[{hooks=[{type=\"command\",command=\"/opt/moa/bin/moa hook codex\",timeout=3}]}]' \
    -c check_for_update_on_startup=false";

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

#[test]
fn resuming_a_codex_session_says_not_yet() {
    let b = TypicalBrain::new();
    let id: SessionId = IDLE_ID.parse().unwrap();
    let at = UtcMs(b.now().wall.0 - 3_600_000);
    let mut snap = b.snapshot();
    snap.sessions.push(Session {
        id,
        agent_kind: AgentKind::Codex,
        account: Some("acct-c".into()),
        cwd: Some("/tmp/lantern".into()),
        start_cwd: Some("/tmp/lantern".into()),
        project_id: None,
        title: Some("boards".into()),
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Ended,
        activity: Activity::Idle,
        activity_at: Some(at),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: None,
        asleep_at: Some(at),
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(at),
    });
    snap.conversations.push(Conversation {
        agent_kind: AgentKind::Codex,
        conversation_id: C1.into(),
        session_id: id,
        store_dir: Some(b.home.join(".codex-c").display().to_string()),
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: at,
        last_seen_at: at,
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    });
    let deps = Deps {
        home: b.home.clone(),
        ..Deps::default()
    };
    let mut st = loaded_with(&b, TOML, deps, snap);
    link_up(&b, &mut st);
    handle_checked(&mut st, Input::StartDrained, b.now());
    listed(&mut st, &b, &[], &[]);
    let op = Op::SessionResume {
        q: IDLE_ID.into(),
        bg: false,
    };
    assert_eq!(
        refused(&b, &mut st, op),
        "moa can't resume a Codex session yet; start a new one with moactl open"
    );
}
