//! `moactl resume <full conversation id>` brings back a Codex conversation moa has never seen
//! (slice 4): the account is found by `--account`, by the file name in an account's folder,
//! or by being the brain's only Codex account; the session is made for the folder `moactl`
//! ran in, as the index's import makes one, and resumed by slice 2's path. What isn't a full
//! id is never looked up; every refusal comes before anything is saved. The folders are real,
//! under the brain's temp home.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use moa_core::change::Change;
use moa_core::effect::{Input, handle_checked};
use moa_core::model::{AgentKind, ConversationReason, Lifecycle, Session, TranscriptCheck};
use moa_core::op::Op;

use common::codex::{
    FLAGS, activity_rows, launched_in, nothing_runs, ready_rig, rollout_in, rollouts_asked,
    rollouts_in,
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

/// A conversation nobody has seen, made up, and one that is held.
const ID: &str = "01b0c000-0000-7000-8000-0000000000aa";

const WRONG_ACCOUNT: &str = "its conversation is in acct-d's folder, not acct-c's; moa won't resume it under the wrong account";
const NO_FOLDER: &str =
    "run moactl resume from the conversation's folder; moa can't tell where it belongs";
const KNOWN: &str = "moa already knows that one; resume it without --account";

/// The brain's toml: `acct-c` with `c_lines` more, `acct-d` when `with_d`, and a brain `other`.
fn toml(with_d: bool, c_lines: &str) -> &'static str {
    let d = if with_d { ACCT_D } else { "" };
    Box::leak(
        format!("{HEAD}{c_lines}\n{d}\n[brains.other]\nfolders = [\"~/other\"]\n\n[conversations]\nhide = []\n").into_boxed_str(),
    )
}

/// The brain ([`toml`]), linked and reconciled; the
/// Lantern folder made, and moa's own agent's folder.
fn rig(with_d: bool, c_lines: &str) -> Rig {
    rig_with(with_d, c_lines, |_, _| TranscriptCheck::Missing)
}

/// [`rig`], with `transcript` as what a search of a Claude account's store finds.
fn rig_with(
    with_d: bool,
    c_lines: &str,
    transcript: fn(&std::path::Path, &str) -> TranscriptCheck,
) -> Rig {
    nothing_runs();
    rollouts_in(&[]);
    let w = World::under(toml(with_d, c_lines));
    let home = w.b.home.clone();
    fs::create_dir_all(home.join("work/Lantern")).unwrap();
    fs::create_dir_all(home.join("data/moa/default/agent")).unwrap();
    ready_rig(w, Vec::new(), |d| {
        d.codex_rollout = rollout_in;
        d.transcript = transcript;
        d.agent_dir = home.join("data/moa/default/agent");
    })
}

fn lantern(r: &Rig) -> PathBuf {
    r.b.home.join("work/Lantern")
}

fn resume(q: &str, account: Option<&str>) -> Op {
    Op::SessionResume {
        q: q.into(),
        bg: false,
        account: account.map(String::from),
    }
}

/// `op` from `folder` is refused with nothing saved and no tab asked for: its sentence.
fn refused_in(r: &mut Rig, folder: Option<&Path>, op: Op) -> String {
    let fx = refused_effects(&r.b, &mut r.st, folder, op);
    assert!(!any_tmux(&fx), "{fx:?}");
    refusal(&fx)
}

/// `resume` of `ask` ([`ID`], in some case) from Lantern (with `account`) makes a Codex session on `store` (a
/// folder name under home) and launches Codex's `resume` for it there.
fn resumes_on(r: &mut Rig, ask: &str, account: Option<&str>, name: &str, store: &str) -> Session {
    let folder = lantern(r);
    let (fx, launch) = launched_in(r, Some(&folder), resume(ask, account), &[]);
    let home = r.b.home.display().to_string();
    let (s, c) = imported(&fx);
    assert_eq!(s.agent_kind, AgentKind::Codex);
    assert_eq!(s.account.as_deref(), Some(name));
    assert_eq!(s.lifecycle, Lifecycle::Ended);
    assert!(s.asleep_at.is_some());
    assert_eq!(
        s.cwd.as_deref(),
        Some(format!("{home}/work/Lantern").as_str())
    );
    assert_eq!(s.start_cwd, s.cwd);
    assert_eq!(s.title.as_deref(), Some("Lantern"));
    assert!(!s.title_locked);
    assert_eq!(c.agent_kind, AgentKind::Codex);
    assert_eq!(c.conversation_id, ID);
    assert_eq!(c.session_id, s.id);
    assert_eq!(c.reason, ConversationReason::Import);
    assert_eq!(
        c.store_dir.as_deref(),
        Some(format!("{home}/{store}").as_str())
    );
    assert_eq!(c.transcript_path, None);
    let feed: Vec<String> = activity_rows(&fx).into_iter().map(|(_, t, _)| t).collect();
    assert_eq!(
        feed,
        [format!("imported Lantern from {name}'s conversations")]
    );

    let (opened, cmds) = the_open(&launch);
    assert_eq!(opened, s.id);
    assert_eq!(
        cmds[0].line(),
        format!(
            "new-window -d -P -F 'P #{{pane_id}} #{{pane_pid}}' -n Lantern -c {home}/work/Lantern \
             -t =moa: -e CODEX_HOME={home}/{store} -e MOA_SESSION={} -e MOA_BRAIN=default \
             /opt/codex resume {ID} {FLAGS} -c 'tui.resume_cwd=\"session\"'",
            s.id
        )
    );
    let now = r.st.session(s.id).unwrap();
    assert_eq!((now.lifecycle, now.asleep_at), (Lifecycle::Live, None));
    s
}

/// The sessions that hold [`ID`] (in either case) as a conversation.
fn holders(r: &Rig) -> usize {
    r.st.sessions()
        .filter(|s| {
            r.st.conversations_of(s.id)
                .any(|c| c.conversation_id.eq_ignore_ascii_case(ID))
        })
        .count()
}

/// Nothing was made for [`ID`].
fn none_made(r: &Rig) {
    assert_eq!(holders(r), 0);
}

#[test]
fn an_id_nobody_knows_is_resumed_on_the_account_that_holds_it() {
    let mut r = rig(true, "");
    rollouts_in(&[".codex-d"]);
    resumes_on(&mut r, ID, None, "acct-d", ".codex-d");
}

#[test]
fn the_only_codex_account_takes_an_id_nobody_holds() {
    let mut r = rig(false, "");
    resumes_on(&mut r, ID, None, "acct-c", ".codex-c");
}

#[test]
fn two_accounts_and_no_file_is_refused() {
    let mut r = rig(true, "");
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, None));
    assert_eq!(
        said,
        "no Codex account's folder holds that conversation; name one with --account"
    );
    none_made(&r);
}

#[test]
fn two_accounts_that_both_hold_it_is_refused() {
    let mut r = rig(true, "");
    rollouts_in(&[".codex-c", ".codex-d"]);
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, None));
    assert_eq!(
        said,
        "acct-c and acct-d each hold that conversation; name one with --account"
    );
    none_made(&r);
}

#[test]
fn account_names_the_one() {
    // Neither holds it, and both do: the named one takes it.
    for has in [&[][..], &[".codex-c", ".codex-d"][..]] {
        let mut r = rig(true, "");
        rollouts_in(has);
        resumes_on(&mut r, ID, Some("acct-c"), "acct-c", ".codex-c");
    }
    // The other one holds it: the named one is the wrong account, as a resume says.
    let mut r = rig(true, "");
    rollouts_in(&[".codex-d"]);
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, Some("acct-c")));
    assert_eq!(said, WRONG_ACCOUNT);
    none_made(&r);
    // And the named one may be the one that holds it.
    let mut r = rig(true, "");
    rollouts_in(&[".codex-d"]);
    resumes_on(&mut r, ID, Some("acct-d"), "acct-d", ".codex-d");
}

#[test]
fn account_must_be_a_listed_codex_account() {
    let mut r = rig(true, "");
    let folder = lantern(&r);
    assert_eq!(
        refused_in(&mut r, Some(&folder), resume(ID, Some("acct-a"))),
        "acct-a isn't a Codex account, so it can't resume a Codex conversation"
    );
    assert_eq!(
        refused_in(&mut r, Some(&folder), resume(ID, Some("nope"))),
        "there's no account called nope"
    );
    none_made(&r);
    assert_eq!(rollouts_asked(), []);
}

#[test]
fn a_named_account_with_no_launcher_is_refused_before_any_listing() {
    let mut r = rig(
        false,
        "\n[accounts.acct-n]\nkind = \"codex\"\nstore = \"~/.codex-n\"",
    );
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, Some("acct-n")));
    assert_eq!(
        said,
        "can't find codex for acct-n: set its launcher in moa.toml"
    );
    none_made(&r);
    assert_eq!(rollouts_asked(), []);
}

#[test]
fn account_with_something_moa_knows_is_refused() {
    let mut r = rig(true, "");
    let folder = lantern(&r);
    // A session, by its handle; its conversation, by its id.
    for q in [tag(A), conv(A)] {
        let said = refused_in(&mut r, Some(&folder), resume(&q, Some("acct-c")));
        assert_eq!(said, KNOWN, "{q}");
    }
    // A row of the index no session holds yet.
    let store = r.b.home.join(".claude-a");
    let row = found(&store, ID, &folder.display().to_string(), "a lamp", 5);
    handle_checked(&mut r.st, Input::Conversations(vec![row]), r.b.now());
    let said = refused_in(&mut r, Some(&folder), resume(ID, Some("acct-c")));
    assert_eq!(said, KNOWN);
    assert_eq!(rollouts_asked(), []);
}

#[test]
fn what_isnt_a_full_id_is_never_looked_up() {
    let mut r = rig(true, "");
    let folder = lantern(&r);
    for q in [
        "01b0c000",
        "01b0c000-0000-7000-8000-00000000000g",
        "01b0c000-0000-7000-8000-0000000000aa ",
        "01b0c000-0000-7000-8000-0000000000aa\n",
        "01b0c000-0000-7000-8000-0000000000a/",
        "01b0c000-0000-7000-8000-0000000000..",
        "../../b0c000-0000-7000-8000-0000000000aa",
    ] {
        let said = refused_in(&mut r, Some(&folder), resume(q, None));
        assert_eq!(said, format!("no session matches '{q}'"), "{q:?}");
    }
    none_made(&r);
    assert_eq!(rollouts_asked(), []);
}

#[test]
fn an_uppercase_id_is_lowercased_for_every_lookup_and_the_row() {
    let upper = ID.to_uppercase();
    // Two accounts: the one whose folder holds the (lowercase) name takes it.
    let mut r = rig(true, "");
    rollouts_in(&[".codex-d"]);
    resumes_on(&mut r, &upper, None, "acct-d", ".codex-d");
    assert!(rollouts_asked().iter().all(|(_, name)| name == ID));
    // Named, and the other account holds it: the wrong account, as for a lowercase id.
    let mut r = rig(true, "");
    rollouts_in(&[".codex-d"]);
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(&upper, Some("acct-c")));
    assert_eq!(said, WRONG_ACCOUNT);
    none_made(&r);
    // A second ask in uppercase finds the session the first made.
    let mut r = rig(false, "");
    let (fx, launch) = launched_in(&mut r, Some(&folder), resume(&upper, None), &[]);
    let (s, c) = imported(&fx);
    assert_eq!(c.conversation_id, ID);
    assert_eq!(the_open(&launch).0, s.id);
    let again = send_from(
        &r.b,
        &mut r.st,
        1,
        2,
        caller_in(Some(&folder)),
        resume(&upper, None),
    );
    assert!(changes(&again).is_empty(), "{again:?}");
    assert!(!any_tmux(&again), "{again:?}");
    bound(&r.b, &mut r.st, s.id, "%9");
    common::codex::pane_exits(&mut r, 9);
    let (fx, launch) = launched_in(&mut r, Some(&folder), resume(&upper, None), &[]);
    assert!(
        !changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::Conversation(_))),
        "{fx:?}"
    );
    assert_eq!(the_open(&launch).0, s.id);
    assert_eq!(holders(&r), 1);
}

/// A transcript by [`ID`] in `acct-a`'s store, and nowhere else.
fn claude_has_it(store: &std::path::Path, id: &str) -> TranscriptCheck {
    if store.ends_with(".claude-a") && id == ID {
        TranscriptCheck::Present(PathBuf::from("/x"))
    } else {
        TranscriptCheck::Missing
    }
}

#[test]
fn a_claude_id_moa_cant_list_is_not_made_a_codex_session() {
    let mut r = rig_with(false, "", claude_has_it);
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, None));
    assert_eq!(said, format!("no session matches '{ID}'"));
    none_made(&r);
    // Named, the account takes it.
    resumes_on(&mut r, ID, Some("acct-c"), "acct-c", ".codex-c");
    // A Codex folder that holds the rollout takes it too.
    let mut r = rig_with(true, "", claude_has_it);
    rollouts_in(&[".codex-d"]);
    resumes_on(&mut r, ID, None, "acct-d", ".codex-d");
    // Two Codex accounts and no rollout: it isn't one to name an account for either.
    let mut r = rig_with(true, "", claude_has_it);
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), resume(ID, None));
    assert_eq!(said, format!("no session matches '{ID}'"));
    none_made(&r);
}

#[test]
fn the_same_id_twice_makes_one_session() {
    let mut r = rig(false, "");
    let folder = lantern(&r);
    let (fx, launch) = launched_in(&mut r, Some(&folder), resume(ID, None), &[]);
    let (s, _) = imported(&fx);
    assert_eq!(the_open(&launch).0, s.id);
    // While its tab is opening, a second ask joins it: nothing saved, nothing launched.
    let again = send_from(
        &r.b,
        &mut r.st,
        1,
        2,
        caller_in(Some(&folder)),
        resume(ID, None),
    );
    assert!(changes(&again).is_empty(), "{again:?}");
    assert!(!any_tmux(&again), "{again:?}");
    assert!(replies(&again).is_empty(), "{again:?}");
    // Once it slept, the id resumes that session.
    bound(&r.b, &mut r.st, s.id, "%9");
    common::codex::pane_exits(&mut r, 9);
    assert_eq!(r.st.session(s.id).unwrap().lifecycle, Lifecycle::Ended);
    let (fx, launch) = launched_in(&mut r, Some(&folder), resume(ID, None), &[]);
    assert!(
        !changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::Conversation(_))),
        "{fx:?}"
    );
    assert_eq!(the_open(&launch).0, s.id);
    assert_eq!(holders(&r), 1);
}

#[test]
fn a_folder_that_isnt_yours_to_run_in_is_refused() {
    let mut r = rig(false, "");
    let home = r.b.home.clone();
    assert_eq!(
        refused_in(&mut r, None, resume(ID, None)),
        format!("no session matches '{ID}'")
    );
    assert_eq!(rollouts_asked(), []);
    let own = home.join("data/moa/default/agent");
    assert_eq!(refused_in(&mut r, Some(&own), resume(ID, None)), NO_FOLDER);
    let gone = home.join("work/Gone");
    assert_eq!(
        refused_in(&mut r, Some(&gone), resume(ID, None)),
        format!("its folder {} is gone", gone.display())
    );
    none_made(&r);

    // A folder another brain owns, and one the account can't run in.
    let mut r = rig(false, "brain = \"other\"");
    let folder = lantern(&r);
    assert_eq!(
        refused_in(&mut r, Some(&folder), resume(ID, None)),
        "that folder belongs to the other brain; resume it there"
    );
    none_made(&r);
    let mut r = rig(false, "only = [\"~/work/elsewhere\"]");
    let folder = lantern(&r);
    assert_eq!(
        refused_in(&mut r, Some(&folder), resume(ID, None)),
        "acct-c can't run sessions in that folder"
    );
    none_made(&r);
}

#[test]
fn a_brain_with_no_codex_account_says_no_session() {
    nothing_runs();
    rollouts_in(&[]);
    let w = World::under(Box::leak(
        HEAD.split("[accounts.acct-c]")
            .next()
            .unwrap()
            .to_string()
            .into_boxed_str(),
    ));
    fs::create_dir_all(w.b.home.join("work/Lantern")).unwrap();
    let mut r = ready_rig(w, Vec::new(), |d| d.codex_rollout = rollout_in);
    let folder = lantern(&r);
    assert_eq!(
        refused_in(&mut r, Some(&folder), resume(ID, None)),
        format!("no session matches '{ID}'")
    );
    assert_eq!(rollouts_asked(), []);
}

#[test]
fn focus_and_send_never_make_a_session() {
    let mut r = rig(false, "");
    let folder = lantern(&r);
    let said = refused_in(&mut r, Some(&folder), Op::SessionFocus { q: ID.into() });
    assert_eq!(said, format!("no session matches '{ID}'"));
    let send = Op::Send {
        session: ID.into(),
        text: "hi".into(),
        task: None,
    };
    let said = refused_in(&mut r, Some(&folder), send);
    assert!(said.contains(ID), "{said}");
    none_made(&r);
    assert_eq!(rollouts_asked(), []);
}
