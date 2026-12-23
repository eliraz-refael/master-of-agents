//! A Codex session resumed on its conversation (slice 2, design §6): `resume`, `focus` of a
//! sleeping session, a `send` to one and `restart` launch Codex's own `resume <id>`, under the
//! account whose folder holds the conversation, and a session with no conversation is
//! started fresh. The folders are real, under the brain's temp home.

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use moa_core::change::Change;
use moa_core::effect::{Effect, Input, TimerKey, handle_checked};
use moa_core::hook::{HookKind, StartSource};
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{Activity, AskStatus, Lifecycle, PaneAgent, Trust};
use moa_core::op::{ConnId, Op, ReqId};
use moa_core::state::{CallerInfo, Deps};
use moa_core::tmux::cmd::Cmd;

use common::codex::{
    FLAGS, activity_rows, add_codex, codex_agent, codex_conversation, codex_hook, launched,
    nothing_runs, open_with, pane_exits, read_rules, ready_rig, rules_hold, rules_written_first,
    runs,
};
use common::rig::*;
use common::*;

const HEAD: &str = r#"
[brains.default]
folders = ["~/work"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"
"#;

const ACCT_D: &str = r#"
[accounts.acct-d]
kind = "codex"
store = "~/.codex-d"
launcher = "/opt/codex"
"#;

const TRUST_NEED: &str = "Codex is asking whether to trust this folder";
const TEXT: &str = "How is it going?";
const WRONG_ACCOUNT: &str = "its conversation is in acct-d's folder, not acct-c's; moa won't resume it under the wrong account";
const RESUME_CWD: &str = "tui.resume_cwd=\"session\"";

thread_local! {
    /// The stores (their last folder name) whose folder `codex_rollout` finds the name in.
    static HAS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    /// The stores `codex_rollout` was asked about, in order.
    static LOOKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn rollout(store: &Path, _: &str) -> bool {
    let name = store.file_name().unwrap().to_string_lossy().into_owned();
    LOOKED.with(|l| l.borrow_mut().push(name.clone()));
    HAS.with(|h| h.borrow().iter().any(|s| *s == name))
}

/// The name is found in the folders of the stores `has` (`.codex-c`, `.codex-d`), and nothing
/// has been looked up yet.
fn found_in(has: &[&'static str]) {
    HAS.with(|h| *h.borrow_mut() = has.to_vec());
    LOOKED.with(|l| l.borrow_mut().clear());
}

fn looked() -> Vec<String> {
    LOOKED.with(|l| l.borrow().clone())
}

/// The brain with Claude's `acct-a`, Codex's `acct-c` and, when `with_d`, `acct-d`.
fn world(with_d: bool) -> World {
    nothing_runs();
    found_in(&[]);
    let toml = if with_d {
        format!("{HEAD}{ACCT_D}")
    } else {
        HEAD.to_string()
    };
    let mut w = World::under(Box::leak(toml.into_boxed_str()));
    let at = earlier(&w.b);
    let store = w.b.home.join(".codex-c");
    fs::create_dir_all(cwd(&w.b, D)).unwrap();
    let s = add_codex(&mut w, D, "acct-c");
    s.lifecycle = Lifecycle::Ended;
    s.asleep_at = Some(at);
    s.activity_why = None;
    w.snap.conversations.push(codex_conversation(D, &store, at));
    w
}

/// `w` loaded, linked and reconciled: tabs %1 to %3 are A, B and C.
fn ready(w: World, tweak: impl FnOnce(&mut Deps)) -> Rig {
    ready_with(w, Vec::new(), tweak)
}

/// [`ready`], with the tabs `more` listed too.
fn ready_with(w: World, more: Vec<String>, tweak: impl FnOnce(&mut Deps)) -> Rig {
    ready_rig(w, more, |d| {
        d.codex_rollout = rollout;
        tweak(d);
    })
}

fn resume_d() -> Op {
    Op::SessionResume {
        q: tag(D),
        bg: false,
        account: None,
    }
}

fn send_to_d(text: &str) -> Op {
    Op::Send {
        session: tag(D),
        text: text.into(),
        task: None,
    }
}

/// The one `new-window` in `fx`.
fn window(fx: &[Effect]) -> &Cmd {
    let (session, cmds) = the_open(fx);
    assert_eq!(session, id(D));
    assert_eq!(cmds.len(), 1);
    &cmds[0]
}

/// The launch of session D's conversation, written out.
fn resume_line(b: &moa_testkit::brain::TypicalBrain, tail: &str) -> String {
    let home = b.home.display();
    format!(
        "new-window -d -P -F 'P #{{pane_id}} #{{pane_pid}}' -n s4 -c {home}/work/s4 -t =moa: \
         -e CODEX_HOME={home}/.codex-c -e MOA_SESSION={} -e MOA_BRAIN=default \
         /opt/codex resume {} {FLAGS} -c 'tui.resume_cwd=\"session\"'{tail}",
        id(D),
        conv(D)
    )
}

/// `resume` refused at once with nothing launched: its sentence and what it saved.
fn refused_with(r: &mut Rig, op: Op) -> (String, Vec<Change>) {
    let fx = send(&r.b, &mut r.st, 1, op);
    assert!(!any_tmux(&fx), "{fx:?}");
    (refusal(&fx), changes(&fx).into_iter().cloned().collect())
}

/// The one thing saved is D marked `resume_failed`, and it is still asleep.
fn marked_failed(r: &Rig, saved: &[Change]) {
    assert!(
        matches!(saved, [Change::Session(s)] if s.id == id(D) && s.resume_failed),
        "{saved:?}"
    );
    assert!(r.session(D).resume_failed);
    assert_eq!(r.session(D).lifecycle, Lifecycle::Ended);
}

#[test]
fn a_sleeping_codex_session_resumes_on_its_conversation() {
    let mut r = ready(world(false), |_| {});
    let fx = launched(&mut r, resume_d(), &[]);
    let cmd = window(&fx);
    assert_eq!(cmd.line(), resume_line(&r.b, ""));
    assert_eq!(cmd.check(), Ok(()));
    let argv = cmd.argv();
    let folder = cwd(&r.b, D);
    // tmux's own `-c` is the session's folder; Codex gets no `-C` and no trust flag.
    assert_eq!(
        argv[argv.iter().position(|a| a == "-c").unwrap() + 1],
        folder
    );
    assert!(
        !argv.iter().any(|a| a == "-C" || a.contains("trust=")),
        "{argv:?}"
    );
    assert!(argv.contains(&RESUME_CWD.to_string()));
    assert!(replies(&fx).is_empty(), "{fx:?}");

    let saved = changes(&fx);
    let Some(Change::Session(s)) = saved.first() else {
        panic!("{saved:?}")
    };
    assert_eq!(s.lifecycle, Lifecycle::Live);
    assert_eq!(s.asleep_at, None);
    assert_eq!(
        (s.activity, s.activity_why.as_deref()),
        (Activity::Idle, Some("not started yet"))
    );
    assert_eq!(s.cwd.as_deref(), Some(folder.as_str()));

    // The tab comes up: the reply names the folder.
    let fx = bound(&r.b, &mut r.st, id(D), "%9");
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("{answers:?}")
    };
    assert_eq!(done.text, format!("resumed s4 in {folder}"));
    assert_eq!(
        display_state(r.session(D), r.b.now().wall),
        (DisplayState::Idle, "not started yet".to_string())
    );
}

#[test]
fn a_resume_runs_in_the_folder_the_session_began_in() {
    let mut w = world(false);
    let elsewhere = w.b.home.join("work/elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let began = cwd(&w.b, D);
    w.snap.sessions.last_mut().unwrap().cwd = Some(elsewhere.display().to_string());
    let mut r = ready(w, |_| {});
    let fx = launched(&mut r, resume_d(), &[]);
    let argv = window(&fx).argv();
    assert_eq!(
        argv[argv.iter().position(|a| a == "-c").unwrap() + 1],
        began
    );
    let saved = changes(&fx);
    let Some(Change::Session(s)) = saved.first() else {
        panic!("{saved:?}")
    };
    assert_eq!(s.cwd.as_deref(), Some(began.as_str()));
}

#[test]
fn a_resume_with_text_ends_with_the_prompt() {
    let mut r = ready(world(false), |_| {});
    let fx = launched(&mut r, send_to_d("Carry on."), &[]);
    let cmd = window(&fx);
    assert_eq!(cmd.line(), resume_line(&r.b, " -- 'Carry on.'"));
    assert_eq!(cmd.argv().last().map(String::as_str), Some("Carry on."));
}

#[test]
fn a_codex_session_with_no_conversation_resumes_fresh() {
    let mut w = world(false);
    w.snap.conversations.retain(|c| c.session_id != id(D));
    let mut r = ready(w, |_| {});
    let fx = launched(&mut r, resume_d(), &[]);
    let cmd = window(&fx);
    let home = r.b.home.display();
    assert_eq!(
        cmd.line(),
        format!(
            "new-window -d -P -F 'P #{{pane_id}} #{{pane_pid}}' -n s4 -c {home}/work/s4 -t =moa: \
             -e CODEX_HOME={home}/.codex-c -e MOA_SESSION={} -e MOA_BRAIN=default \
             /opt/codex -C {home}/work/s4 {FLAGS}",
            id(D)
        )
    );
    assert!(
        !changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::Conversation(_)))
    );
    assert_eq!(r.st.conversations_of(id(D)).count(), 0);
    assert_eq!(looked(), Vec::<String>::new());
}

#[test]
fn a_resume_shows_the_trust_need() {
    let mut r = ready(world(false), |d| d.codex_trust = |_, _| Trust::NoEntry);
    launched(&mut r, resume_d(), &[]);
    bound(&r.b, &mut r.st, id(D), "%9");
    assert_eq!(
        display_state(r.session(D), r.b.now().wall),
        (DisplayState::Waiting, TRUST_NEED.to_string())
    );
}

#[test]
fn the_first_event_after_a_resume_is_the_same_conversation() {
    let mut r = ready(world(false), |_| {});
    launched(&mut r, resume_d(), &[]);
    bound(&r.b, &mut r.st, id(D), "%9");
    let hook = codex_hook(
        &r.b,
        id(D),
        &conv(D),
        1,
        1_000,
        HookKind::SessionStarted {
            source: StartSource::Resume,
        },
    );
    let now = r.later(1_000);
    handle_checked(&mut r.st, hook, now);
    assert_eq!(r.st.conversations_of(id(D)).count(), 1);
    assert_eq!(r.session(D).activity, Activity::Idle);
    assert_eq!(r.session(D).lifecycle, Lifecycle::Live);
}

#[test]
fn a_name_in_another_codex_accounts_folder_refuses() {
    // Only acct-d's folder has it: refused, marked, nothing launched. Its own is looked at
    // first.
    let mut r = ready(world(true), |_| {});
    found_in(&[".codex-d"]);
    let (text, saved) = refused_with(&mut r, resume_d());
    assert_eq!(text, WRONG_ACCOUNT);
    marked_failed(&r, &saved);
    assert_eq!(looked(), [".codex-c", ".codex-d"]);

    // Both have it: it launches, the own folder alone asked.
    let mut r = ready(world(true), |_| {});
    found_in(&[".codex-c", ".codex-d"]);
    let fx = launched(&mut r, resume_d(), &[]);
    assert_eq!(window(&fx).line(), resume_line(&r.b, ""));
    // (The checks run again when the tabs are listed: each time the same.)
    assert_eq!(looked(), [".codex-c", ".codex-c"]);

    // Neither has it (Codex may be moving its layout): it launches.
    let mut r = ready(world(true), |_| {});
    found_in(&[]);
    let fx = launched(&mut r, resume_d(), &[]);
    assert_eq!(window(&fx).line(), resume_line(&r.b, ""));
    assert_eq!(looked(), [".codex-c", ".codex-d", ".codex-c", ".codex-d"]);

    // One Codex account: nothing is listed at all, though the name is nowhere.
    let mut r = ready(world(false), |_| {});
    found_in(&[".codex-d"]);
    let fx = launched(&mut r, resume_d(), &[]);
    assert_eq!(window(&fx).line(), resume_line(&r.b, ""));
    assert_eq!(looked(), Vec::<String>::new());
}

#[test]
fn an_unsafe_id_is_never_looked_for() {
    let mut w = world(true);
    w.conversation(D).conversation_id = "../../etc".into();
    let mut r = ready(w, |_| {});
    found_in(&[".codex-d"]);
    let (text, saved) = refused_with(&mut r, resume_d());
    assert_eq!(text, "that conversation's id isn't one moa can resume");
    assert!(saved.is_empty(), "{saved:?}");
    assert_eq!(looked(), Vec::<String>::new());
}

#[test]
fn the_kinds_must_match() {
    let mut w = world(false);
    let claude_store = w.b.home.join(".claude-a").display().to_string();
    w.conversation(D).store_dir = Some(claude_store);
    let mut r = ready(w, |_| {});
    let (text, saved) = refused_with(&mut r, resume_d());
    assert_eq!(
        text,
        "acct-a isn't a Codex account, so it can't resume a Codex conversation"
    );
    assert!(saved.is_empty(), "{saved:?}");
}

/// Tab %9, in session D's folder and bound to nobody, runs `agent`: the answer to the
/// resume's pane query.
fn resume_beside(agent: impl FnOnce(&Path) -> PaneAgent) -> (Rig, Vec<Effect>) {
    let w = world(false);
    runs(pid(9), agent(&w.b.home));
    let mut r = ready(w, |_| {});
    let own = cwd(&r.b, D);
    let fx = launched(&mut r, resume_d(), &[pane(9, "", &own)]);
    (r, fx)
}

#[test]
fn a_codex_already_running_its_conversation_refuses() {
    let (_, fx) =
        resume_beside(|home| codex_agent(Some(&home.join(".codex-c")), Some(&conv(D)), None, None));
    assert_eq!(
        refusal(&fx),
        "it's already running in tab %9; adopt it with moactl adopt %9"
    );
    assert!(!any_tmux(&fx), "{fx:?}");
}

#[test]
fn a_claude_naming_the_same_id_does_not_refuse() {
    let (r, fx) = resume_beside(|_| claude(Some(conv(D)), None));
    assert_eq!(window(&fx).line(), resume_line(&r.b, ""));
}

/// Session D live in tab %4 (a Codex moa doesn't track, its row saying a turn ended), and
/// `moactl restart` of it up to the listing that sends the kill and the launch.
fn restarting_d(tweak: impl FnOnce(&mut Deps)) -> (Rig, Vec<Effect>) {
    let mut w = world(false);
    let at = earlier(&w.b);
    let s = w.snap.sessions.last_mut().unwrap();
    s.lifecycle = Lifecycle::Live;
    s.asleep_at = None;
    s.last_seen_at = Some(at);
    s.activity = Activity::Idle;
    s.activity_why = Some("All done".into());
    w.snap.pane_bindings.push(binding(D, G1, 4, false));
    let home = w.b.home.clone();
    runs(
        pid(4),
        codex_agent(Some(&home.join(".codex-c")), Some(&conv(D)), None, None),
    );
    let tab = adopted(4, &tag(D), &cwd(&w.b, D));
    let mut r = ready_with(w, vec![tab], tweak);
    let fx = send(&r.b, &mut r.st, 1, Op::SessionRestart { q: tag(D) });
    assert!(queried(&fx), "{fx:?}");
    let lines = [abc(&r.b), vec![adopted(4, &tag(D), &cwd(&r.b, D))]].concat();
    let fx = r.listed(&lines, &[]);
    (r, fx)
}

#[test]
fn a_restart_resumes_codex_under_moa() {
    let (mut r, fx) = restarting_d(|_| {});
    // The old tab is killed, then the resume launches.
    let sent = sent(&fx);
    let kill = sent
        .iter()
        .position(|c| c.line() == "kill-pane -t %4")
        .unwrap();
    let open = sent.iter().position(|c| c.name() == "new-window").unwrap();
    assert!(kill < open, "{sent:?}");
    assert_eq!(sent[open].line(), resume_line(&r.b, ""));
    let fx = bound(&r.b, &mut r.st, id(D), "%9");
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("{answers:?}")
    };
    assert_eq!(done.text, "restarted s4 under moa");
}

#[test]
fn a_restarted_codex_session_says_not_started_yet() {
    let (r, _) = restarting_d(|_| {});
    let s = r.session(D);
    assert_eq!(s.activity, Activity::Idle);
    assert_eq!(s.activity_why.as_deref(), Some("not started yet"));
    assert_eq!(s.activity_at, Some(r.b.now().wall));
    assert_eq!(s.last_seen_at, Some(r.b.now().wall));
}

#[test]
fn a_restarted_codex_tab_in_an_untrusted_folder_shows_the_need() {
    let (mut r, _) = restarting_d(|d| d.codex_trust = |_, _| Trust::NoEntry);
    bound(&r.b, &mut r.st, id(D), "%9");
    assert_eq!(
        display_state(r.session(D), r.b.now().wall),
        (DisplayState::Waiting, TRUST_NEED.to_string())
    );
}

#[test]
fn a_restarted_codex_tab_takes_no_ask_until_a_turn_ends() {
    let (mut r, _) = restarting_d(|_| {});
    bound(&r.b, &mut r.st, id(D), "%9");
    let ask = Op::Ask {
        to: tag(D),
        text: TEXT.into(),
        timeout_s: 540,
    };
    let caller = CallerInfo {
        moa_session: Some(id(A).to_string()),
        ..CallerInfo::default()
    };
    let input = Input::Client {
        conn: ConnId(2),
        req: ReqId(1),
        caller,
        op: ask,
    };
    let now = r.b.now();
    let fx = handle_checked(&mut r.st, input, now);
    assert!(
        !fx.iter().any(|e| format!("{e:?}").contains("paste-buffer")),
        "{fx:?}"
    );
    let now = r.later(1_000);
    let fx = handle_checked(&mut r.st, Input::Timer(TimerKey::Asks), now);
    assert!(
        !fx.iter().any(|e| format!("{e:?}").contains("paste-buffer")),
        "{fx:?}"
    );
    let asks: Vec<_> = r.st.asks().filter(|a| a.text == TEXT).collect();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].status, AskStatus::Pending);
}

const FAILED_RESUME: &str = "Codex stopped before the conversation came back: it may have no such conversation in acct-c's folder; start it fresh with moactl open";
const ENDED_UNHEARD: &str = "the resumed Codex tab of session {id} ended before any event";

/// The one activity row `fx` saves is moa's failed-resume sentence, tied to session D.
fn says_failed(fx: &[Effect]) {
    assert_eq!(
        activity_rows(fx),
        [(
            "brain".to_string(),
            FAILED_RESUME.to_string(),
            Some(id(D).to_string())
        )],
        "{fx:?}"
    );
}

/// Session D is asleep and `resume_failed` is `failed`.
fn asleep_failed(r: &Rig, failed: bool) {
    let s = r.session(D);
    assert_eq!(s.lifecycle, Lifecycle::Ended);
    assert!(s.asleep_at.is_some());
    assert_eq!(s.resume_failed, failed);
}

/// D resumed and its tab `%9` bound.
fn resumed_and_bound() -> Rig {
    let mut r = ready(world(false), |_| {});
    launched(&mut r, resume_d(), &[]);
    bound(&r.b, &mut r.st, id(D), "%9");
    r
}

/// A first event from D's Codex, `plus_ms` after the brain's now.
fn heard(r: &mut Rig, seq: u32, plus_ms: i64) {
    let hook = codex_hook(
        &r.b,
        id(D),
        &conv(D),
        seq,
        plus_ms,
        HookKind::SessionStarted {
            source: StartSource::Resume,
        },
    );
    let now = r.later(plus_ms);
    handle_checked(&mut r.st, hook, now);
}

#[test]
fn a_resumed_tab_that_ends_before_any_event_is_a_failed_resume() {
    let mut r = resumed_and_bound();
    let fx = pane_exits(&mut r, 9);
    asleep_failed(&r, true);
    says_failed(&fx);
    assert!(
        has_log(&fx, &ENDED_UNHEARD.replace("{id}", &id(D).to_string())),
        "{fx:?}"
    );
    assert!(r.st.binding(id(D)).is_none());
}

#[test]
fn an_exit_before_the_launch_is_answered_is_a_failed_resume_too() {
    let mut r = ready(world(false), |_| {});
    launched(&mut r, resume_d(), &[]);
    // The pane exits, then tmux's answer to the new window names it.
    let early = pane_exits(&mut r, 9);
    assert!(activity_rows(&early).is_empty(), "{early:?}");
    let fx = bound(&r.b, &mut r.st, id(D), "%9");
    asleep_failed(&r, true);
    says_failed(&fx);
    assert!(
        has_log(&fx, &ENDED_UNHEARD.replace("{id}", &id(D).to_string())),
        "{fx:?}"
    );
}

#[test]
fn one_event_before_the_end_is_no_failure() {
    let mut r = resumed_and_bound();
    heard(&mut r, 1, 1_000);
    let fx = pane_exits(&mut r, 9);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
    assert!(logs(&fx).is_empty(), "{fx:?}");
}

#[test]
fn closing_or_sleeping_a_resumed_tab_is_no_failure() {
    let ops = [
        Op::SessionClose { q: tag(D) },
        Op::SessionSleep {
            qs: vec![tag(D)],
            idle_ms: None,
            dry_run: false,
        },
    ];
    for op in ops {
        let mut r = resumed_and_bound();
        let fx = send(&r.b, &mut r.st, 2, op);
        assert!(
            activity_rows(&fx).iter().all(|(who, _, _)| who != "brain"),
            "{fx:?}"
        );
        let fx = pane_exits(&mut r, 9);
        assert!(!r.session(D).resume_failed);
        assert_ne!(r.session(D).lifecycle, Lifecycle::Live);
        assert!(activity_rows(&fx).is_empty(), "{fx:?}");
        assert!(logs(&fx).is_empty(), "{fx:?}");
    }
}

#[test]
fn a_fresh_start_that_ends_is_no_failure() {
    // The no-conversation resume.
    let mut w = world(false);
    w.snap.conversations.retain(|c| c.session_id != id(D));
    let mut r = ready(w, |_| {});
    launched(&mut r, resume_d(), &[]);
    bound(&r.b, &mut r.st, id(D), "%9");
    let fx = pane_exits(&mut r, 9);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");

    // An `open`.
    let mut r = ready(world(false), |_| {});
    let path = r.b.home.join("work/s9");
    fs::create_dir_all(&path).unwrap();
    let fx = send(&r.b, &mut r.st, 2, open_with(&path, Some("acct-c"), None));
    let (opened, _) = the_open(&fx);
    bound(&r.b, &mut r.st, opened, "%9");
    let fx = pane_exits(&mut r, 9);
    let s = r.st.session(opened).unwrap();
    assert_eq!(s.lifecycle, Lifecycle::Ended);
    assert!(!s.resume_failed);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
}

#[test]
fn the_next_start_clears_the_mark() {
    let mut r = resumed_and_bound();
    pane_exits(&mut r, 9);
    asleep_failed(&r, true);
    launched(&mut r, resume_d(), &[]);
    assert!(!r.session(D).resume_failed);
    bound(&r.b, &mut r.st, id(D), "%10");
    heard(&mut r, 1, 1_000);
    assert!(!r.session(D).resume_failed);
    let fx = pane_exits(&mut r, 10);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_resumed_tab_closed_by_hand_is_no_failure() {
    let mut r = resumed_and_bound();
    // tmux's listing no longer shows the tab: no exit was reported for it.
    let lines = abc(&r.b);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let fx = refreshed(&r.b, &mut r.st, &lines, &[]);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
    assert!(
        !logs(&fx)
            .iter()
            .any(|l| l.contains("ended before any event")),
        "{fx:?}"
    );
}

/// A tracked session can't be restarted, so this is the untracked shape the restart test above
/// uses: a live Codex session in a tab moa doesn't track, restarted by id.
#[test]
fn a_restart_of_a_silent_resumed_tab_is_no_failure_of_the_old_one() {
    let mut w = world(false);
    let s = w.snap.sessions.last_mut().unwrap();
    s.lifecycle = Lifecycle::Live;
    s.asleep_at = None;
    w.snap.pane_bindings.push(binding(D, G1, 4, false));
    let home = w.b.home.clone();
    runs(
        pid(4),
        codex_agent(Some(&home.join(".codex-c")), Some(&conv(D)), None, None),
    );
    let old = adopted(4, &tag(D), &cwd(&w.b, D));
    let mut r = ready_with(w, vec![old.clone()], |_| {});
    let fx = send(&r.b, &mut r.st, 2, Op::SessionRestart { q: tag(D) });
    assert!(queried(&fx), "{fx:?}");
    let fx = r.listed(&[abc(&r.b), vec![old]].concat(), &[]);
    assert!(
        sent(&fx).iter().any(|c| c.line() == "kill-pane -t %4"),
        "{fx:?}"
    );
    // The old tab's exit comes after the restart's commit: nothing changes.
    let fx = pane_exits(&mut r, 4);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
    assert_eq!(r.session(D).lifecycle, Lifecycle::Live);
    assert!(!r.session(D).resume_failed);
    // The new tab ends before any event: that is a failed resume.
    bound(&r.b, &mut r.st, id(D), "%9");
    let fx = pane_exits(&mut r, 9);
    asleep_failed(&r, true);
    says_failed(&fx);
}

#[test]
fn a_mark_does_not_outlive_its_session_across_a_reload() {
    let w = world(false);
    let mut fresh = w.snap.clone();
    fresh.conversations.retain(|c| c.session_id != id(D));
    let mut r = ready(w, |_| {});
    launched(&mut r, resume_d(), &[]);
    // The reload shows D asleep: its mark is gone.
    r.input(Input::Reload {
        snapshot: Box::new(fresh),
        refuse_writes: None,
    });
    r.connect(G1);
    r.listed(&abc(&r.b), &[]);
    // Live again without a resume by id (no conversation): its agent goes before any event.
    launched(&mut r, resume_d(), &[]);
    bound(&r.b, &mut r.st, id(D), "%9");
    let fx = pane_exits(&mut r, 9);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
}

/// The batch that held a restart's commit failed: the reload brings D back live in its old
/// tab, and the restart's resuming mark with it unless the lost launch took it off. The old
/// tab's Codex then ends by itself, and no resume ever ran, so that is no failed resume.
#[test]
fn a_restart_moa_lost_leaves_no_resuming_mark_on_the_old_tab() {
    let mut w = world(false);
    let s = w.snap.sessions.last_mut().unwrap();
    s.lifecycle = Lifecycle::Live;
    s.asleep_at = None;
    w.snap.pane_bindings.push(binding(D, G1, 4, false));
    let snap = w.snap.clone();
    let home = w.b.home.clone();
    runs(
        pid(4),
        codex_agent(Some(&home.join(".codex-c")), Some(&conv(D)), None, None),
    );
    let old = adopted(4, &tag(D), &cwd(&w.b, D));
    let mut r = ready_with(w, vec![old.clone()], |_| {});
    send(&r.b, &mut r.st, 2, Op::SessionRestart { q: tag(D) });
    let fx = r.listed(&[abc(&r.b), vec![old]].concat(), &[]);
    assert!(sent(&fx).iter().any(|c| c.name() == "new-window"), "{fx:?}");
    // The commit was lost: the reload shows D live and bound as before.
    r.input(Input::Reload {
        snapshot: Box::new(snap),
        refuse_writes: None,
    });
    assert_eq!(r.session(D).lifecycle, Lifecycle::Live);
    let fx = pane_exits(&mut r, 4);
    asleep_failed(&r, false);
    assert!(activity_rows(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_resume_writes_them_too() {
    rules_hold(None);
    let mut r = ready(world(false), |d| d.read_text = read_rules);
    let fx = launched(&mut r, resume_d(), &[]);
    rules_written_first(&fx, &r.b.home);
}
