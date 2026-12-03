//! `suggest` and `suggestion yes|no|later|ls` on the typical brain, with the real moactl
//! grammar (today is Sunday 2026-11-15, noon in New York).

mod common;

use std::path::{Path, PathBuf};

use moa_core::change::Change;
use moa_core::config::BrainName;
use moa_core::effect::{Effect, Input, LogLevel, Publish, handle_checked};
use moa_core::model::{
    Choice, HistoryKind, ProjectId, ProjectStatus, Suggestion, SuggestionAction, SuggestionId,
    SuggestionStatus, TaskId, TaskStatus,
};
use moa_core::op::{Answer, ChoiceSpec, ConnId, Done, NoParams, Op, ReqId};
use moa_core::publish::CoreEvent;
use moa_core::state::{CallerInfo, Deps, LoadNote, State};
use moa_core::{Now, UtcMs};
use moa_testkit::brain::{TypicalBrain, run};
use moa_testkit::ids::*;

fn deps(b: &TypicalBrain) -> Deps {
    Deps {
        parse_action: Some(moa_proto::cli::parse_action),
        canonical: |p| p.to_path_buf(),
        home: b.home.clone(),
        ..Deps::default()
    }
}

fn typical() -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let st = b.state_with(deps(&b));
    (b, st)
}

fn ok(st: &mut State, op: Op, now: &Now) -> Done {
    run(st, op, now).unwrap()
}

fn err(st: &mut State, op: Op, now: &Now) -> String {
    run(st, op, now).unwrap_err().0
}

fn effects(st: &mut State, op: Op, now: &Now) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now.clone(),
    )
}

fn suggest(text: &str, actions: &[&str]) -> Op {
    Op::Suggest {
        text: text.into(),
        actions: actions.iter().map(|a| a.to_string()).collect(),
        task: None,
        choices: vec![],
    }
}

fn answer(id: i64, a: Answer) -> Op {
    Op::SuggestionAnswer {
        id: Some(id),
        answer: a,
    }
}

fn row(st: &State, id: i64) -> moa_core::model::Suggestion {
    st.suggestions().find(|s| s.id.0 == id).unwrap().clone()
}

fn persists(fx: &[Effect]) -> Vec<&Vec<Change>> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn activity_texts(fx: &[Effect]) -> Vec<String> {
    persists(fx)
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            Change::Activity(a) => Some(a.text.clone()),
            _ => None,
        })
        .collect()
}

fn ui_texts(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Event(CoreEvent::Ui { text })) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// A kind per effect, in order.
fn shape(fx: &[Effect]) -> Vec<&'static str> {
    fx.iter()
        .map(|e| match e {
            Effect::Persist(_) => "persist",
            Effect::Publish(Publish::Model(_)) => "model",
            Effect::Publish(Publish::Event(_)) => "event",
            Effect::Reply { .. } => "reply",
            _ => "other",
        })
        .collect()
}

fn startup(b: &TypicalBrain, deps: Deps) -> (State, Vec<Effect>) {
    let mut config = b.config();
    config.canonicalize_with(deps.canonical);
    let mut st = State::new(BrainName::default_brain(), config).with_deps(deps);
    let fx = handle_checked(&mut st, Input::Startup(Box::new(b.snapshot())), b.now());
    (st, fx)
}

#[test]
fn startup_flags_the_action_the_spike_could_not_run() {
    let b = TypicalBrain::new();
    let (mut st, fx) = startup(&b, deps(&b));
    let want = "an action doesn't parse as moactl";
    assert_eq!(row(&st, 1).actions_invalid.as_deref(), Some(want));
    assert_eq!(row(&st, 2).actions_invalid, None);
    assert_eq!(row(&st, 4).actions_invalid, None);
    // The flag is saved, before anything is published, and logged with an id only.
    let saved = persists(&fx);
    assert_eq!(saved.len(), 1);
    assert!(matches!(&saved[0][..], [Change::Suggestion(s)] if s.id == SuggestionId(1)));
    assert!(fx.iter().any(|e| matches!(e, Effect::Log(l)
        if l.level == LogLevel::Warn && l.message.contains("suggestion #1"))));
    let now = b.now();
    assert_eq!(
        err(&mut st, answer(1, Answer::Yes), &now),
        "suggestion #1 has actions moa can't run; answer no or later"
    );
    // No grammar, nothing flagged.
    let (st, fx) = startup(&b, Deps::default());
    assert_eq!(row(&st, 1).actions_invalid, None);
    assert!(persists(&fx).is_empty());
}

#[test]
fn startup_leaves_a_suggestion_with_an_unknown_value_alone() {
    let b = TypicalBrain::new();
    let mut snap = b.snapshot();
    for key in ["#1", "#2"] {
        snap.unknown.push(LoadNote {
            table: "suggestions",
            key: key.into(),
            reason: "status",
        });
    }
    let d = deps(&b);
    let mut st = State::new(BrainName::default_brain(), b.config()).with_deps(d);
    let fx = handle_checked(&mut st, Input::Startup(Box::new(snap)), b.now());
    assert_eq!(row(&st, 1).actions_invalid, None);
    assert!(persists(&fx).is_empty());
    let now = b.now();
    assert_eq!(
        err(&mut st, answer(1, Answer::Yes), &now),
        "suggestion #1 has a value this build doesn't know; update moa"
    );
    assert_eq!(
        err(&mut st, answer(1, Answer::No), &now),
        "suggestion #1 has a value this build doesn't know; update moa"
    );
    assert_eq!(row(&st, 1).status, SuggestionStatus::Open);
    // #2's action is valid, so without the guard it would run and commit, and only then the
    // suggestion's own write would be refused.
    let s1 = st.resolve(S1_WORKING).unwrap();
    let title = st.session(s1).unwrap().title.clone();
    let fx = effects(&mut st, answer(2, Answer::Yes), &now);
    assert_eq!(
        moa_core::effect::reply_of(&fx)
            .unwrap()
            .as_ref()
            .unwrap_err()
            .0,
        "suggestion #2 has a value this build doesn't know; update moa"
    );
    assert_eq!(st.session(s1).unwrap().title, title);
    assert_ne!(title.as_deref(), Some("New name"));
    assert!(persists(&fx).is_empty());
}

/// Only the user says yes: moa's own `suggestion yes` is refused, with actions or without,
/// and changes nothing; its `later` and `no` still go.
#[test]
fn only_the_user_says_yes() {
    let (b, mut st) = typical();
    let now = b.now();
    let made = |st: &mut State, text: &str, actions: &[&str]| {
        ok(st, suggest(text, actions), &now).data["id"]
            .as_i64()
            .unwrap()
    };
    let plain = made(&mut st, "Read the Harbor notes before the call?", &[]);
    let acting = made(
        &mut st,
        "Note that Kite waits?",
        &["note 'Kite waits on the domain'"],
    );
    let moa = CallerInfo {
        moa_session: Some("moa".into()),
        ..CallerInfo::default()
    };
    let as_moa = |st: &mut State, op: Op| {
        handle_checked(
            st,
            Input::Client {
                conn: ConnId(1),
                req: ReqId(1),
                caller: moa.clone(),
                op,
            },
            now.clone(),
        )
    };
    for id in [plain, acting] {
        let fx = as_moa(&mut st, answer(id, Answer::Yes));
        let reply = moa_core::effect::reply_of(&fx).unwrap().clone();
        assert_eq!(
            reply.unwrap_err().0,
            "only the user says yes to a suggestion"
        );
        assert!(persists(&fx).is_empty(), "{fx:?}");
        assert_eq!(row(&st, id).status, SuggestionStatus::Open);
    }
    let fx = as_moa(&mut st, answer(plain, Answer::Later));
    assert!(moa_core::effect::reply_of(&fx).unwrap().is_ok(), "{fx:?}");
    assert_eq!(row(&st, plain).status, SuggestionStatus::Later);
    let fx = as_moa(&mut st, answer(acting, Answer::No));
    assert!(moa_core::effect::reply_of(&fx).unwrap().is_ok(), "{fx:?}");
    assert_eq!(row(&st, acting).status, SuggestionStatus::Rejected);
}

#[test]
fn imported_suggestion_two_runs() {
    let (b, mut st) = typical();
    let now = b.now();
    let d = ok(&mut st, answer(2, Answer::Yes), &now);
    assert_eq!(d.text, "done");
    let s1 = st.resolve(S1_WORKING).unwrap();
    assert_eq!(st.session(s1).unwrap().title.as_deref(), Some("New name"));
    let s = row(&st, 2);
    assert_eq!(s.status, SuggestionStatus::Accepted);
    assert_eq!(s.resolved_at, Some(now.wall));
    assert_eq!(s.result.as_deref(), Some("done"));
}

#[test]
fn suggest_validates_and_refuses_duplicates() {
    let (b, mut st) = typical();
    let now = b.now();
    let start = "Start the board?";
    let fx = effects(
        &mut st,
        suggest(start, &["task set 1 --status active"]),
        &now,
    );
    assert_eq!(
        moa_core::effect::reply_of(&fx)
            .unwrap()
            .as_ref()
            .unwrap()
            .text,
        "suggestion #5: the user sees it with yes / later / no buttons"
    );
    assert_eq!(activity_texts(&fx), ["suggests #5: Start the board?"]);
    let s = row(&st, 5);
    assert_eq!(s.status, SuggestionStatus::Open);
    assert_eq!(s.actions_raw, None);
    assert_eq!(s.created_at, now.wall);
    assert_eq!(s.actions[0].verb, "task");

    let fx = effects(
        &mut st,
        suggest(start, &["task set 1 --status active"]),
        &now,
    );
    assert_eq!(
        moa_core::effect::reply_of(&fx)
            .unwrap()
            .as_ref()
            .unwrap()
            .text,
        "already suggested (#5)"
    );
    assert!(persists(&fx).is_empty());

    assert_eq!(
        err(&mut st, suggest("Tidy", &["rm -rf x"]), &now),
        "--do 'rm -rf x': a suggestion can run moactl archive, close, group, note, project, send, set, task, term close"
    );
    assert!(
        err(&mut st, suggest("Tidy", &["task 1 --status done"]), &now)
            .starts_with("--do 'task 1 --status done': invalid value '1'")
    );
    assert!(
        err(&mut st, suggest("Tidy", &["note 'oops"]), &now).starts_with("--do 'note 'oops': ")
    );
    assert_eq!(st.suggestions().count(), 5);
}

#[test]
fn suggest_without_the_grammar_refuses_actions() {
    let b = TypicalBrain::new();
    let mut st = b.state();
    let now = b.now();
    assert_eq!(
        err(&mut st, suggest("Do it", &["note x"]), &now),
        "suggestions need the moactl grammar"
    );
    // Without actions it is only text.
    assert!(run(&mut st, suggest("Just a thought", &[]), &now).is_ok());
}

#[test]
fn yes_runs_every_action_in_one_transaction() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        suggest(
            "Do the lot",
            &[
                "task set 1 --status active",
                "note 'board ordered' --project Lantern",
                "task set 99 --status done",
                "close 3f9a1c52",
            ],
        ),
        &now,
    );
    let notes = st.notes().count();
    let fx = effects(&mut st, answer(5, Answer::Yes), &now);
    let reply = moa_core::effect::reply_of(&fx).unwrap().as_ref().unwrap();
    assert_eq!(
        reply.text,
        "done; but task set 99 --status done: no task #99; close 3f9a1c52: moa isn't open in a terminal yet; run moa first"
    );
    let t1 = st.tasks().find(|t| t.id == TaskId(1)).unwrap();
    assert_eq!(t1.status, TaskStatus::Active);
    assert_eq!(st.notes().count(), notes + 1);
    assert!(st.notes().any(|n| n.text == "board ordered"));
    assert_eq!(shape(&fx), ["persist", "model", "event", "reply"]);
    let saved = persists(&fx);
    assert_eq!(saved.len(), 1);
    let c = saved[0];
    assert!(c.iter().any(|c| matches!(c, Change::Task(_))));
    assert!(c.iter().any(|c| matches!(c, Change::Note(_))));
    assert!(c.iter().any(|c| matches!(c, Change::Suggestion(_))));
    assert!(c.iter().any(|c| matches!(c, Change::Event(_))));
    assert!(
        activity_texts(&fx)
            .iter()
            .any(|t| t.starts_with("noted (fact): board ordered"))
    );
    let failed = "task set 99 --status done: no task #99; close 3f9a1c52: moa isn't open in a terminal yet; run moa first";
    assert_eq!(
        row(&st, 5).result.as_deref(),
        Some(failed),
        "the failures are the result"
    );
    // The task's own ui event (none: set doesn't log one) isn't needed; the suggestion's is.
    assert!(ui_texts(&fx).contains(&format!(
        "accepted suggestion #5: Do the lot (failed: {failed})"
    )));
}

/// `<home>/link/x` is `<home>/private/x`.
fn through_link(p: &Path) -> PathBuf {
    p.components()
        .map(|c| {
            if c.as_os_str() == "link" {
                "private".into()
            } else {
                c.as_os_str().to_owned()
            }
        })
        .collect()
}

#[test]
fn an_action_path_is_canonicalised_like_a_typed_one() {
    let b = TypicalBrain::new();
    let d = Deps {
        canonical: through_link,
        ..deps(&b)
    };
    let mut st = b.state_with(d);
    let now = b.now();
    let typed = b.home.join("link");
    let action = format!("project Shore --add {}", typed.display());
    ok(&mut st, suggest("Add Shore?", &[&action]), &now);
    assert_eq!(ok(&mut st, answer(5, Answer::Yes), &now).text, "done");
    let p = st.projects().find(|p| p.name == "Shore").unwrap();
    assert_eq!(p.path.as_deref(), b.home.join("private").to_str());
    assert_eq!(p.status, ProjectStatus::Active);
    assert!(p.id > ProjectId(0));
}

#[test]
fn project_add_matches_an_imported_path_typed_the_same_way() {
    let b = TypicalBrain::new();
    let private = b.home.join("private");
    std::fs::create_dir_all(private.join("shore")).unwrap();
    std::os::unix::fs::symlink(&private, b.home.join("link")).unwrap();
    let mut snap = b.snapshot();
    let at = UtcMs(1);
    snap.projects.push(moa_core::model::Project {
        id: ProjectId(50),
        name: "Shore".into(),
        path: Some(b.home.join("link").join("shore").display().to_string()),
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: None,
        created_at: at,
        updated_at: at,
        look_at: None,
        hint: None,
    });
    let d = Deps {
        canonical: |p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()),
        ..deps(&b)
    };
    let mut config = b.config();
    config.canonicalize_with(d.canonical);
    let mut st = State::new(BrainName::default_brain(), config).with_deps(d);
    handle_checked(&mut st, Input::Startup(Box::new(snap)), b.now());
    let now = b.now();
    let e = err(
        &mut st,
        Op::ProjectAdd {
            name: "Other".into(),
            path: b.home.join("link").join("shore"),
            summary: None,
        },
        &now,
    );
    assert!(
        e.starts_with("there's already a project named 'Other' or for "),
        "{e}"
    );
}

#[test]
fn no_and_later_and_already_answered() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(&mut st, answer(2, Answer::No), &now);
    assert_eq!(
        moa_core::effect::reply_of(&fx)
            .unwrap()
            .as_ref()
            .unwrap()
            .text,
        "rejected"
    );
    assert_eq!(
        ui_texts(&fx),
        ["rejected suggestion #2: Rename the working session"]
    );
    let s = row(&st, 2);
    assert_eq!(s.status, SuggestionStatus::Rejected);
    assert_eq!(s.resolved_at, Some(now.wall));
    // No was no: the action did not run.
    let s1 = st.resolve(S1_WORKING).unwrap();
    assert_ne!(st.session(s1).unwrap().title.as_deref(), Some("New name"));

    assert_eq!(ok(&mut st, answer(1, Answer::Later), &now).text, "later");
    assert_eq!(row(&st, 1).status, SuggestionStatus::Later);
    // Later can still be answered.
    assert_eq!(ok(&mut st, answer(4, Answer::Later), &now).text, "later");
    assert_eq!(ok(&mut st, answer(1, Answer::No), &now).text, "rejected");

    assert_eq!(
        err(&mut st, answer(2, Answer::Yes), &now),
        "suggestion #2 is already rejected"
    );
    assert_eq!(
        err(&mut st, answer(3, Answer::No), &now),
        "suggestion #3 is already rejected"
    );
    for op in [
        Op::SuggestionAnswer {
            id: None,
            answer: Answer::Yes,
        },
        answer(99, Answer::Yes),
    ] {
        assert_eq!(err(&mut st, op, &now), "moactl suggestion yes|no|later ID");
    }
}

#[test]
fn suggestion_ls_matches_the_spike_layout() {
    let (b, mut st) = typical();
    let now = b.now();
    let text = ok(&mut st, Op::SuggestionLs(NoParams), &now).text;
    insta::assert_snapshot!("suggestion_ls_matches_the_spike_layout", text);
}

/// A suggestion may close a terminal, and run `term` no other way: opening one on a yes is
/// nothing anybody asked for.
#[test]
fn a_suggestion_may_close_terminals() {
    let (b, mut st) = typical();
    let now = b.now();
    let made = ok(
        &mut st,
        suggest("Close Kite's shell", &["term close 4"]),
        &now,
    );
    let n = made.data["id"].as_i64().unwrap();
    assert_eq!(row(&st, n).actions[0].args, ["close", "4"]);
    for act in ["term ~/private/kite", "term ls"] {
        assert_eq!(
            err(&mut st, suggest("Open Kite", &[act]), &now),
            format!("--do '{act}': a suggestion can run term only as term close")
        );
    }
}

/// `close` runs from a suggestion through the same transaction (R15): the session ends,
/// and its tab is killed once the whole answer is saved.
#[test]
fn a_suggestion_can_close_a_session() {
    let toml = "[brains.default]\nfolders = [\"~/work\"]\nopen_account = \"acct-a\"\n\n\
                [accounts.acct-a]\nkind = \"claude\"\nstore = \"~/.claude-a\"\nlauncher = \"/opt/claude\"\n";
    let b = TypicalBrain::new();
    let deps = Deps {
        session_plugin: PathBuf::from(common::PLUGIN),
        ..deps(&b)
    };
    let mut st = common::loaded_with(&b, toml, deps, b.snapshot());
    common::link_up(&b, &mut st);
    handle_checked(&mut st, Input::StartDrained, b.now());
    common::listed(&mut st, &b, &[], &[]);
    let open = Op::SessionOpen {
        path: b.home.join("work/lantern"),
        account: None,
        title: None,
        group: None,
        prompt: None,
        bg: true,
    };
    let id = common::the_open(&common::send(&b, &mut st, 1, open)).0;
    common::feed(
        &b,
        &mut st,
        moa_core::effect::TmuxIn::Replies {
            conn: 1,
            token: moa_core::effect::TmuxToken::Open(id),
            results: vec![Ok(vec!["P %7 4242".into()])],
        },
    );
    let now = b.now();
    let handle = st.handle_of(id);
    let made = ok(
        &mut st,
        suggest("Close lantern", &[&format!("close {handle}")]),
        &now,
    );
    let n = made.data["id"].as_i64().unwrap();

    let fx = effects(&mut st, answer(n, Answer::Yes), &now);
    assert_eq!(
        moa_core::effect::reply_of(&fx)
            .unwrap()
            .as_ref()
            .unwrap()
            .text,
        "done"
    );
    let s = st.session(id).unwrap();
    assert_eq!(s.lifecycle, moa_core::model::Lifecycle::Ended);
    assert!(s.asleep_at.is_none());
    let kill = moa_core::tmux::cmd::Cmd::new("kill-pane").args(["-t", "%7"]);
    let killed = fx
        .iter()
        .position(
            |e| matches!(e, Effect::Tmux { conn: 1, cmds, token: None } if cmds == std::slice::from_ref(&kill)),
        )
        .unwrap_or_else(|| panic!("the tab is killed: {fx:?}"));
    let saved = fx
        .iter()
        .position(|e| matches!(e, Effect::Persist(_)))
        .unwrap();
    assert!(saved < killed, "{fx:?}");
    assert_eq!(persists(&fx).len(), 1, "one transaction: {fx:?}");
}

/// `suggest`, from moa's agent (its caller is moa), at `now`.
fn moa_suggests(st: &mut State, now: &Now, text: &str) -> Vec<Effect> {
    let caller = CallerInfo {
        moa_session: Some("moa".into()),
        ..CallerInfo::default()
    };
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(9),
            caller,
            op: suggest(text, &[]),
        },
        now.clone(),
    )
}

/// The `suggestion` rows `fx` saved: their thread and body.
fn suggestion_cards(fx: &[Effect]) -> Vec<(String, serde_json::Value)> {
    persists(fx)
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            Change::Feed(r) if r.kind == "suggestion" => {
                Some((r.thread_id.clone(), serde_json::from_str(&r.body).unwrap()))
            }
            _ => None,
        })
        .collect()
}

/// D7: a new suggestion is a card in the console too: a `suggestion` row `{"id", "text"}` in
/// the turn's thread, saved in the suggestion's own commit. A duplicate writes none.
#[test]
fn a_suggestion_is_carded() {
    use common::central::{first_turn, moa};
    let b = TypicalBrain::new();
    let mut st = moa(&b);
    let now = b.now();
    first_turn(&mut st, &now, "th-1", false);
    let text = "Archive the Beacon spike";
    let fx = moa_suggests(&mut st, &now, text);
    let commits = persists(&fx);
    assert_eq!(commits.len(), 1, "one commit");
    let id = commits[0]
        .iter()
        .find_map(|c| match c {
            Change::Suggestion(s) => Some(s.id.0),
            _ => None,
        })
        .expect("the suggestion is in the commit");
    assert_eq!(
        suggestion_cards(&fx),
        [("th-1".into(), serde_json::json!({ "id": id, "text": text }))]
    );
    assert_eq!(row(&st, id).status, SuggestionStatus::Open);

    let fx = moa_suggests(&mut st, &now, text);
    assert!(persists(&fx).is_empty(), "a duplicate saves nothing");
}

/// D7: with no thread open the card goes in the newest saved thread, of any account; with no
/// thread at all there is no card, and the suggestion is saved all the same.
#[test]
fn a_card_goes_to_the_newest_thread() {
    use common::central::{moa, moa_with, thread};
    let b = TypicalBrain::new();
    let now = b.now();
    let t = now.wall.0;
    let threads = vec![
        thread(
            "th-a",
            "acct-a",
            now.local_day.yesterday().unwrap(),
            t - 86_400_000,
        ),
        thread("th-b", "acct-b", now.local_day, t - 60_000),
    ];
    let mut st = moa_with(&b, "acct-a", threads);
    let fx = moa_suggests(&mut st, &now, "Set Kite's due date");
    let cards = suggestion_cards(&fx);
    assert_eq!(cards.len(), 1, "one card");
    assert_eq!(cards[0].0, "th-b");

    let mut st = moa(&b);
    let fx = moa_suggests(&mut st, &now, "Set Kite's due date");
    assert_eq!(persists(&fx).len(), 1, "the suggestion is saved");
    assert!(suggestion_cards(&fx).is_empty(), "no card");
    assert!(st.suggestions().any(|s| s.text == "Set Kite's due date"));
}

// ---------- cards with choices ----------

/// A card `text` with `choices` (label, actions), coaching task `task` when given.
fn card(text: &str, task: Option<i64>, choices: &[(&str, &[&str])]) -> Op {
    Op::Suggest {
        text: text.into(),
        actions: vec![],
        task,
        choices: choices
            .iter()
            .map(|(label, actions)| ChoiceSpec {
                label: label.to_string(),
                actions: actions.iter().map(|a| a.to_string()).collect(),
            })
            .collect(),
    }
}

fn choose(id: i64, choice: &str) -> Op {
    Op::SuggestionChoose {
        id,
        choice: choice.into(),
    }
}

/// The reply's text, or its refusal.
fn reply_text(fx: &[Effect]) -> Result<String, String> {
    match moa_core::effect::reply_of(fx).expect("a reply") {
        Ok(done) => Ok(done.text.clone()),
        Err(e) => Err(e.0.clone()),
    }
}

/// The `task_history` rows `fx` saved: (task, kind, detail).
fn history(fx: &[Effect]) -> Vec<(i64, HistoryKind, Option<String>)> {
    persists(fx)
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            Change::TaskEvent(e) => Some((e.task_id.0, e.kind, e.detail.clone())),
            _ => None,
        })
        .collect()
}

/// The suggestion rows `fx` saved.
fn saved_suggestions(fx: &[Effect]) -> Vec<Suggestion> {
    persists(fx)
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            Change::Suggestion(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// Every history row task `id` has, oldest first: (kind, detail).
fn task_history(st: &State, id: i64) -> Vec<(HistoryKind, Option<String>)> {
    let mut rows = st.history_of(TaskId(id), usize::MAX);
    rows.reverse();
    rows.into_iter()
        .map(|e| (e.kind, e.detail.clone()))
        .collect()
}

fn as_moa(st: &mut State, op: Op, now: &Now) -> Vec<Effect> {
    let caller = CallerInfo {
        moa_session: Some("moa".into()),
        ..CallerInfo::default()
    };
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller,
            op,
        },
        now.clone(),
    )
}

const ORDER: &str = "Order the dimmer board today?";

/// The card for task 1 the tests share: #5, "start it" sets it active, "help me buy it" has
/// no actions.
fn order_card() -> Op {
    card(
        ORDER,
        Some(1),
        &[
            ("start it", &["task set 1 --status active"]),
            ("help me buy it", &[]),
        ],
    )
}

#[test]
fn a_card_with_choices_is_made_and_carded() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(&mut st, order_card(), &now);
    assert_eq!(
        reply_text(&fx).unwrap(),
        "suggestion #5: the user sees it with buttons 1 start it, 2 help me buy it, n not now"
    );
    let s = row(&st, 5);
    assert_eq!(s.status, SuggestionStatus::Open);
    assert_eq!(s.task_id, Some(TaskId(1)));
    assert!(s.actions.is_empty());
    assert_eq!(s.chosen, None);
    let labels: Vec<&str> = s.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["start it", "help me buy it"]);
    assert_eq!(s.choices[0].actions[0].line(), "task set 1 --status active");
    assert!(s.choices[1].actions.is_empty());
    // One commit: the row, moa's activity line and the task's `carded` row.
    assert_eq!(persists(&fx).len(), 1);
    assert_eq!(activity_texts(&fx), [format!("suggests #5: {ORDER}")]);
    assert_eq!(
        history(&fx),
        [(1, HistoryKind::Carded, Some("#5".to_string()))]
    );
    assert_eq!(
        task_history(&st, 1),
        [(HistoryKind::Carded, Some("#5".to_string()))]
    );

    // Without a task: no history, and the labels are kept trimmed.
    let fx = effects(
        &mut st,
        card("Tea or coffee?", None, &[("  tea ", &[]), ("coffee", &[])]),
        &now,
    );
    assert_eq!(history(&fx), []);
    let s = row(&st, 6);
    assert_eq!(s.task_id, None);
    assert_eq!(s.choices[0].label, "tea");
}

/// An old client's `suggest`, with neither `task` nor `choices`, still decodes.
#[test]
fn a_suggest_without_the_new_fields_decodes() {
    let op: Op =
        serde_json::from_str(r#"{"method":"suggest","params":{"text":"t","actions":[]}}"#).unwrap();
    assert_eq!(
        op,
        Op::Suggest {
            text: "t".into(),
            actions: vec![],
            task: None,
            choices: vec![],
        }
    );
    let op: Op = serde_json::from_str(
        r#"{"method":"suggest","params":{"text":"t","task":1,"choices":[{"label":"x"}]}}"#,
    )
    .unwrap();
    assert_eq!(op, card("t", Some(1), &[("x", &[])]));
}

#[test]
fn choices_are_validated() {
    let (b, mut st) = typical();
    let now = b.now();
    let ten: Vec<String> = (1..=10).map(|i| format!("choice {i}")).collect();
    let ten: Vec<(&str, &[&str])> = ten.iter().map(|l| (l.as_str(), &[][..])).collect();
    let nine = &ten[..9];
    let long = "x".repeat(41);
    let forty = "y".repeat(40);
    let mut with_actions = card("T", None, &[("a", &[])]);
    if let Op::Suggest { actions, .. } = &mut with_actions {
        actions.push("note x".into());
    }
    let cases: Vec<(Op, String)> = vec![
        (
            Op::Suggest {
                text: "T".into(),
                actions: vec![],
                task: Some(1),
                choices: vec![],
            },
            "--task needs --choice".into(),
        ),
        (card("T", None, &ten), "a card has at most 9 choices".into()),
        (card("T", None, &[("a", &[]), ("   ", &[])]), "a choice needs a label".into()),
        (
            card("T", None, &[("do\nthat", &[])]),
            "choice 'do\\nthat' has a line break or control character".into(),
        ),
        (
            card("T", None, &[("do\tthat", &[])]),
            "choice 'do\\tthat' has a line break or control character".into(),
        ),
        (
            card("T", None, &[(&long, &[])]),
            format!("choice '{long}' is over 40 characters"),
        ),
        (
            card("T", None, &[("12", &[])]),
            "choice '12' can't be a number: 1-9 pick a choice by its place".into(),
        ),
        (
            card("T", None, &[("N", &[])]),
            "choice 'N' is moa's own: n and not now are always there".into(),
        ),
        (
            card("T", None, &[(" Not Now ", &[])]),
            "choice 'Not Now' is moa's own: n and not now are always there".into(),
        ),
        (
            card("T", None, &[("Tea", &[]), ("tea ", &[])]),
            "two choices are labelled 'tea'".into(),
        ),
        (
            with_actions,
            "a card with --choice has no --do of its own: each --do goes with its --choice"
                .into(),
        ),
        (card("T", Some(99), &[("a", &[])]), "no task #99".into()),
        (card("T", Some(2), &[("a", &[])]), "task #2 is closed".into()),
        (card("T", Some(4), &[("a", &[])]), "task #4 is closed".into()),
        (
            card("T", Some(1), &[("a", &["note ok"]), ("b", &["rm -rf x"])]),
            "--do 'rm -rf x': a suggestion can run moactl archive, close, group, note, project, send, set, task, term close".into(),
        ),
    ];
    for (op, want) in cases {
        let fx = effects(&mut st, op, &now);
        assert_eq!(reply_text(&fx), Err(want.clone()));
        assert!(persists(&fx).is_empty(), "{want}: {fx:?}");
    }
    assert_eq!(st.suggestions().count(), 4, "none was made");
    // Nine choices, a 40-character label and a label with a digit in it are fine.
    let fx = effects(&mut st, card("Nine", None, nine), &now);
    assert!(reply_text(&fx).is_ok(), "{fx:?}");
    let fx = effects(
        &mut st,
        card("Forty", None, &[(&forty, &[]), ("v2", &[])]),
        &now,
    );
    assert!(reply_text(&fx).is_ok(), "{fx:?}");
}

#[test]
fn a_new_card_for_the_task_replaces_the_open_one() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, order_card(), &now);
    let plain = ok(&mut st, suggest("A plain thought", &[]), &now).data["id"]
        .as_i64()
        .unwrap();
    let other = ok(&mut st, card("Survey?", Some(3), &[("go", &[])]), &now).data["id"]
        .as_i64()
        .unwrap();

    let later = Now::at(UtcMs(now.wall.0 + 60_000), now.mono, now.tz.clone());
    let fx = effects(
        &mut st,
        card("Order it now?", Some(1), &[("order", &[])]),
        &later,
    );
    let new = row(&st, other + 1);
    assert_eq!(
        reply_text(&fx).unwrap(),
        format!(
            "suggestion #{}: the user sees it with buttons 1 order, n not now; it replaces #5",
            new.id
        )
    );
    // One commit: the old card closed as ignored, its `ignored` row, the new card and its
    // `carded` row.
    assert_eq!(persists(&fx).len(), 1, "{fx:?}");
    let old = row(&st, 5);
    assert_eq!(old.status, SuggestionStatus::Closed);
    assert_eq!(old.result.as_deref(), Some("ignored"));
    assert_eq!(old.resolved_at, Some(later.wall));
    assert_eq!(
        history(&fx),
        [
            (1, HistoryKind::Ignored, Some("#5".to_string())),
            (1, HistoryKind::Carded, Some(format!("#{}", new.id))),
        ]
    );
    // Another task's card and a plain suggestion stay open.
    assert_eq!(row(&st, other).status, SuggestionStatus::Open);
    assert_eq!(row(&st, plain).status, SuggestionStatus::Open);
    let saved: Vec<i64> = saved_suggestions(&fx).iter().map(|s| s.id.0).collect();
    assert_eq!(saved, [5, new.id.0]);

    // The same text again is the duplicate, and closes nothing.
    let fx = effects(
        &mut st,
        card("Order it now?", Some(1), &[("order", &[])]),
        &later,
    );
    assert_eq!(
        reply_text(&fx).unwrap(),
        format!("already suggested (#{})", new.id)
    );
    assert!(persists(&fx).is_empty());
    assert_eq!(row(&st, new.id.0).status, SuggestionStatus::Open);

    // The same text for another task is that task's own card, not a duplicate: it is made,
    // and replaces that task's card.
    let fx = effects(
        &mut st,
        card("Order it now?", Some(3), &[("order", &[])]),
        &later,
    );
    let third = row(&st, new.id.0 + 1);
    assert_eq!(third.task_id.map(|t| t.0), Some(3));
    assert_eq!(third.status, SuggestionStatus::Open);
    assert_eq!(persists(&fx).len(), 1, "{fx:?}");
    assert_eq!(row(&st, other).status, SuggestionStatus::Closed);
    assert_eq!(row(&st, new.id.0).status, SuggestionStatus::Open);
}

#[test]
fn choosing_runs_that_choice_only_and_writes_chose() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        card(
            ORDER,
            Some(1),
            &[
                ("start it", &["task set 1 --status active"]),
                ("note it", &["note 'board ordered' --project Lantern"]),
            ],
        ),
        &now,
    );
    let notes = st.notes().count();
    // By number.
    let fx = effects(&mut st, choose(5, "1"), &now);
    assert_eq!(reply_text(&fx).unwrap(), "chose start it: done");
    assert_eq!(persists(&fx).len(), 1, "one commit: {fx:?}");
    let t1 = st.tasks().find(|t| t.id == TaskId(1)).unwrap();
    assert_eq!(t1.status, TaskStatus::Active);
    assert_eq!(st.notes().count(), notes, "the other choice didn't run");
    let s = row(&st, 5);
    assert_eq!(s.status, SuggestionStatus::Accepted);
    assert_eq!(s.chosen.as_deref(), Some("start it"));
    assert_eq!(s.result.as_deref(), Some("done"));
    assert_eq!(s.resolved_at, Some(now.wall));
    assert_eq!(
        history(&fx),
        [(1, HistoryKind::Chose, Some("start it".to_string()))]
    );
    assert!(ui_texts(&fx).contains(&format!("accepted suggestion #5: {ORDER} (chose start it)")));

    // By label: exact, then ignoring case.
    ok(
        &mut st,
        card(
            "Note the lease?",
            Some(5),
            &[("Note It", &["note 'lease replied'"]), ("skip", &[])],
        ),
        &now,
    );
    let fx = effects(&mut st, choose(6, "note it"), &now);
    assert_eq!(reply_text(&fx).unwrap(), "chose Note It: done");
    assert!(st.notes().any(|n| n.text == "lease replied"));
    assert_eq!(row(&st, 6).chosen.as_deref(), Some("Note It"));
    assert_eq!(
        history(&fx),
        [(5, HistoryKind::Chose, Some("Note It".to_string()))]
    );
    ok(
        &mut st,
        card("Which?", None, &[("tea", &[]), ("coffee", &[])]),
        &now,
    );
    let fx = effects(&mut st, choose(7, "coffee"), &now);
    assert_eq!(
        reply_text(&fx).unwrap(),
        "chose coffee: moa acts on it when it's free"
    );
    assert_eq!(history(&fx), [], "no task, no history");
    let s = row(&st, 7);
    assert_eq!(s.result.as_deref(), Some("waiting for moa"));

    // Neither a place nor a label: the choices are listed.
    ok(
        &mut st,
        card("Again?", None, &[("do that", &[]), ("help me buy it", &[])]),
        &now,
    );
    for bad in ["3", "0", "maybe", ""] {
        assert_eq!(
            err(&mut st, choose(8, bad), &now),
            "suggestion #8's choices: 1 do that, 2 help me buy it, n not now"
        );
    }
}

#[test]
fn not_now_closes_a_task_card_and_is_later_without_a_task() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, order_card(), &now);
    let fx = effects(&mut st, choose(5, "n"), &now);
    assert_eq!(reply_text(&fx).unwrap(), "not now");
    assert_eq!(persists(&fx).len(), 1);
    let s = row(&st, 5);
    assert_eq!(s.status, SuggestionStatus::Closed);
    assert_eq!(s.result.as_deref(), Some("not now"));
    assert_eq!(s.resolved_at, Some(now.wall));
    assert_eq!(s.chosen, None);
    assert_eq!(
        history(&fx),
        [(1, HistoryKind::NotNow, Some("#5".to_string()))]
    );
    assert_eq!(
        st.tasks().find(|t| t.id == TaskId(1)).unwrap().status,
        TaskStatus::Todo,
        "no action ran"
    );
    assert!(ui_texts(&fx).contains(&format!("closed suggestion #5: {ORDER} (not now)")));

    // Without a task it is today's later: it waits, and can be answered again.
    ok(
        &mut st,
        card("Tea or coffee?", None, &[("tea", &[]), ("coffee", &[])]),
        &now,
    );
    let fx = effects(&mut st, choose(6, "Not Now"), &now);
    assert_eq!(reply_text(&fx).unwrap(), "later");
    assert_eq!(history(&fx), []);
    let s = row(&st, 6);
    assert_eq!(s.status, SuggestionStatus::Later);
    assert_eq!(s.result, None);
    assert_eq!(
        ok(&mut st, choose(6, "2"), &now).text,
        "chose coffee: moa acts on it when it's free"
    );
    assert_eq!(row(&st, 6).status, SuggestionStatus::Accepted);
}

/// Review focus 2: a choice whose second action fails keeps the first, is accepted with the
/// failure as its result, and still writes `chose`, all in one commit.
#[test]
fn a_failing_action_still_records_the_choice() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        card(
            ORDER,
            Some(1),
            &[("finish", &["task set 1 --status done", "task skip 1"])],
        ),
        &now,
    );
    let fx = effects(&mut st, choose(5, "finish"), &now);
    let failed = "task skip 1: task #1 is done; only an open task can be skipped";
    assert_eq!(
        reply_text(&fx).unwrap(),
        format!("chose finish: done; but {failed}")
    );
    assert_eq!(
        st.tasks().find(|t| t.id == TaskId(1)).unwrap().status,
        TaskStatus::Done
    );
    let s = row(&st, 5);
    assert_eq!(s.status, SuggestionStatus::Accepted);
    assert_eq!(s.chosen.as_deref(), Some("finish"));
    assert_eq!(s.result.as_deref(), Some(failed));
    let saved = persists(&fx);
    assert_eq!(saved.len(), 1, "one commit: {fx:?}");
    assert!(
        saved[0]
            .iter()
            .any(|c| matches!(c, Change::Task(t) if t.id == TaskId(1)))
    );
    assert!(
        history(&fx).contains(&(1, HistoryKind::Chose, Some("finish".to_string()))),
        "{fx:?}"
    );
    assert!(ui_texts(&fx).contains(&format!(
        "accepted suggestion #5: {ORDER} (chose finish) (failed: {failed})"
    )));
}

/// Review focus 1: a card answered twice, or replaced before the answer came, refuses the
/// second answer and writes no history twice.
#[test]
fn a_card_answered_twice_is_refused() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, order_card(), &now);
    ok(&mut st, choose(5, "2"), &now);
    for again in ["2", "1", "n"] {
        let fx = effects(&mut st, choose(5, again), &now);
        assert_eq!(
            reply_text(&fx),
            Err("suggestion #5 is already accepted".into())
        );
        assert!(persists(&fx).is_empty());
    }
    // yes, later or no on it says it's answered, not that it has choices.
    assert_eq!(
        err(&mut st, answer(5, Answer::Yes), &now),
        "suggestion #5 is already accepted"
    );
    assert_eq!(
        task_history(&st, 1),
        [
            (HistoryKind::Carded, Some("#5".to_string())),
            (HistoryKind::Chose, Some("help me buy it".to_string())),
        ]
    );

    // A click on a card a newer one just replaced.
    ok(&mut st, card("Survey?", Some(3), &[("go", &[])]), &now);
    ok(&mut st, card("Survey now?", Some(3), &[("go", &[])]), &now);
    let fx = effects(&mut st, choose(6, "go"), &now);
    assert_eq!(
        reply_text(&fx),
        Err("suggestion #6 is already closed".into())
    );
    assert!(persists(&fx).is_empty());
    let kinds: Vec<HistoryKind> = task_history(&st, 3).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        kinds,
        [
            HistoryKind::Carded,
            HistoryKind::Ignored,
            HistoryKind::Carded
        ]
    );
}

#[test]
fn only_the_user_chooses() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, order_card(), &now);
    for choice in ["1", "help me buy it"] {
        let fx = as_moa(&mut st, choose(5, choice), &now);
        assert_eq!(
            reply_text(&fx),
            Err("only the user chooses on a card".into())
        );
        assert!(persists(&fx).is_empty());
        assert_eq!(row(&st, 5).status, SuggestionStatus::Open);
    }
    let fx = as_moa(&mut st, choose(5, "not now"), &now);
    assert_eq!(reply_text(&fx).unwrap(), "not now");
    assert_eq!(row(&st, 5).status, SuggestionStatus::Closed);
}

#[test]
fn yes_on_a_choice_card_and_choose_on_a_plain_one_are_refused() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, order_card(), &now);
    for a in [Answer::Yes, Answer::No, Answer::Later] {
        let fx = effects(&mut st, answer(5, a), &now);
        assert_eq!(
            reply_text(&fx),
            Err("suggestion #5 has choices: moactl suggestion answer 5 CHOICE".into())
        );
        assert!(persists(&fx).is_empty());
    }
    assert_eq!(row(&st, 5).status, SuggestionStatus::Open);
    let fx = effects(&mut st, choose(1, "1"), &now);
    assert_eq!(
        reply_text(&fx),
        Err("suggestion #1 has no choices: answer yes, later or no".into())
    );
    assert!(persists(&fx).is_empty());
    assert_eq!(err(&mut st, choose(99, "1"), &now), "no suggestion #99");
}

#[test]
fn ls_lists_choices_and_their_actions() {
    let (b, mut st) = typical();
    let now = b.now();
    let before = ok(&mut st, Op::SuggestionLs(NoParams), &now).text;
    ok(
        &mut st,
        card(
            ORDER,
            Some(1),
            &[
                ("start it", &["task set 1 --status active", "note 'on it'"]),
                ("help me buy it", &[]),
            ],
        ),
        &now,
    );
    let text = ok(&mut st, Op::SuggestionLs(NoParams), &now).text;
    assert_eq!(
        text,
        format!(
            "{before}\n#5 [open] {ORDER}  (task #1)\n  1 start it  (runs: task set 1 --status active; note 'on it')\n  2 help me buy it\n  n not now"
        )
    );
}

fn action(verb: &str, args: &[&str]) -> SuggestionAction {
    SuggestionAction {
        verb: verb.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
    }
}

#[test]
fn startup_flags_a_choice_action_that_no_longer_parses() {
    let b = TypicalBrain::new();
    let mut snap = b.snapshot();
    let base = snap.suggestions[0].clone();
    let with = |id: i64, choices: Vec<Choice>| Suggestion {
        id: SuggestionId(id),
        text: format!("Card {id}"),
        status: SuggestionStatus::Open,
        actions: vec![],
        actions_raw: None,
        actions_invalid: None,
        result: None,
        task_id: None,
        choices,
        chosen: None,
        ..base.clone()
    };
    snap.suggestions.push(with(
        10,
        vec![
            Choice {
                label: "fine".into(),
                actions: vec![action("note", &["x"])],
            },
            Choice {
                label: "broken".into(),
                actions: vec![action("rm", &["-rf", "x"])],
            },
            Choice {
                label: "just say".into(),
                actions: vec![],
            },
        ],
    ));
    snap.suggestions.push(with(
        11,
        vec![Choice {
            label: "fine".into(),
            actions: vec![action("note", &["x"])],
        }],
    ));
    let d = deps(&b);
    let mut st = State::new(BrainName::default_brain(), b.config()).with_deps(d);
    let fx = handle_checked(&mut st, Input::Startup(Box::new(snap)), b.now());
    let want = "an action doesn't parse as moactl";
    assert_eq!(row(&st, 10).actions_invalid.as_deref(), Some(want));
    assert_eq!(row(&st, 11).actions_invalid, None);
    let flagged: Vec<i64> = saved_suggestions(&fx).iter().map(|s| s.id.0).collect();
    assert!(
        flagged.contains(&10) && !flagged.contains(&11),
        "{flagged:?}"
    );
    let now = b.now();
    // A flagged card's choices with actions don't run; one without, and not now, still go.
    for choice in ["fine", "broken"] {
        assert_eq!(
            err(&mut st, choose(10, choice), &now),
            "suggestion #10 can't run that choice's actions; choose another or not now"
        );
    }
    assert_eq!(
        ok(&mut st, choose(10, "just say"), &now).text,
        "chose just say: moa acts on it when it's free"
    );
    // ls says so.
    let text = ok(&mut st, Op::SuggestionLs(NoParams), &now).text;
    assert!(
        text.contains("#11 [open] Card 11\n  1 fine  (runs: note x)\n  n not now"),
        "{text}"
    );
}
