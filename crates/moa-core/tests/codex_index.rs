//! The index lists the Codex conversations moa has seen (slice 4): each is a row of the
//! `conversations` table of a Codex session of this brain, listed with its session's title
//! and start folder, beside the Claude conversations a scan found, in the one newest-first
//! order. What can't be placed (a store no listed Codex account owns, a session with no
//! folder, a hidden folder) is left out. A row resolves to the session of its own account's
//! kind. The folders are made up and never touched.

mod common;

use std::fs;

use moa_core::UtcMs;
use moa_core::conversations::IndexRow;
use moa_core::effect::{Effect, TimerKey};
use moa_core::model::{Conversation, Lifecycle};
use moa_core::op::Op;
use moa_core::state::Deps;

use common::codex::{RIG_TOML, add_codex, codex_conversation, launched, ready_rig};
use common::rig::*;
use common::*;

/// [`RIG_TOML`], with the folder `~/work/secret` hidden: `acct-a` is Claude's, `acct-c` and
/// `acct-h` are Codex's.
fn toml() -> &'static str {
    Box::leak(format!("{RIG_TOML}\n[conversations]\nhide = [\"~/work/secret\"]\n").into_boxed_str())
}

/// Codex conversations, made up.
const LAMP: &str = "01b0c000-0000-7000-8000-000000000001";
const OLD: &str = "01b0c000-0000-7000-8000-000000000002";
const OTHER: &str = "01b1d111-0000-7000-8000-000000000003";

/// A Codex conversation `id` of session `n` on `store`, last seen at `at`.
fn conv_of(n: u8, id: &str, store: &std::path::Path, at: UtcMs) -> Conversation {
    Conversation {
        conversation_id: id.into(),
        ..codex_conversation(n, store, at)
    }
}

/// The brain with Codex session D (`acct-c`, titled `Lamp`, started in `lantern`) asleep on
/// conversation [`LAMP`] last seen an hour ago.
fn world() -> World {
    let mut w = World::under(toml());
    let at = earlier(&w.b);
    let lantern = w.b.home.join("work/lantern");
    let store = w.b.home.join(".codex-c");
    let s = add_codex(&mut w, D, "acct-c");
    s.title = Some("Lamp".into());
    s.start_cwd = Some(lantern.display().to_string());
    s.lifecycle = Lifecycle::Ended;
    s.asleep_at = Some(at);
    s.activity_why = None;
    w.snap.conversations.push(conv_of(D, LAMP, &store, at));
    w
}

fn rig(w: World) -> Rig {
    w.load(no_agent)
}

fn row<'a>(rows: &'a [IndexRow], id: &str) -> &'a IndexRow {
    rows.iter().find(|r| r.id == id).unwrap()
}

#[test]
fn a_codex_conversation_moa_saw_is_listed() {
    let r = rig(world());
    let rows = r.st.conversation_index();
    assert_eq!(
        rows,
        [IndexRow {
            id: LAMP.into(),
            account: "acct-c".into(),
            folder: r.b.home.join("work/lantern").display().to_string(),
            title: "Lamp".into(),
            last_used: earlier(&r.b),
            transcript: String::new(),
            store: r.b.home.join(".codex-c").display().to_string(),
            session: Some("01b0c000".into()),
        }]
    );
    assert_eq!(r.st.handle_of(id(D)), "01b0c000");

    let mut r = r;
    let fx = send(
        &r.b,
        &mut r.st,
        1,
        Op::Conversations {
            words: vec!["lamp".into()],
        },
    );
    let answers = replies(&fx);
    let [(_, Ok(done))] = answers.as_slice() else {
        panic!("{answers:?}")
    };
    assert!(
        done.text.ends_with("· acct-c · session 01b0c000"),
        "{}",
        done.text
    );
    assert!(done.text.contains("Lamp"), "{}", done.text);
}

#[test]
fn a_title_less_session_is_listed_by_its_folders_last_part() {
    let mut w = world();
    w.snap.sessions.last_mut().unwrap().title = None;
    let r = rig(w);
    assert_eq!(r.st.conversation_index()[0].title, "lantern");
}

#[test]
fn a_session_with_only_a_cwd_is_listed_in_it() {
    let mut w = world();
    let s = w.snap.sessions.last_mut().unwrap();
    s.start_cwd = None;
    let folder = s.cwd.clone().unwrap();
    let r = rig(w);
    assert_eq!(r.st.conversation_index()[0].folder, folder);
}

#[test]
fn it_sorts_among_claudes_rows() {
    let mut r = rig(world());
    let a = store(&r.b, ".claude-a");
    let work = r.b.home.join("work/q").display().to_string();
    // The Codex conversation was last seen an hour before the typical now.
    let hour_before = earlier(&r.b).0 / 60_000;
    told(
        &r.b,
        &mut r.st,
        vec![
            found(&a, "older", &work, "older", hour_before - 5),
            found(&a, "newer", &work, "newer", hour_before + 5),
        ],
    );
    assert_eq!(ids(&r.st.conversation_index()), ["newer", LAMP, "older"]);
}

#[test]
fn every_conversation_of_a_codex_session_is_listed() {
    let mut w = world();
    let store = w.b.home.join(".codex-c");
    let before = UtcMs(earlier(&w.b).0 - 600_000);
    w.snap.conversations.push(conv_of(D, OLD, &store, before));
    let r = rig(w);
    let rows = r.st.conversation_index();
    assert_eq!(ids(&rows), [LAMP, OLD]);
    // The one session, under its current conversation's handle.
    assert!(
        rows.iter()
            .all(|r| r.session.as_deref() == Some("01b0c000"))
    );
    assert_eq!(row(&rows, OLD).last_used, before);
    assert_eq!(row(&rows, OLD).title, "Lamp");
}

#[test]
fn what_cant_be_placed_isnt_listed() {
    let mut w = world();
    let at = earlier(&w.b);
    let home = w.b.home.clone();
    let codex_c = home.join(".codex-c");
    // E: a store no listed account owns. F: a Claude account's store. G: no folder at all.
    // H: a hidden folder.
    let cases = [
        (
            E,
            "01e0e000-0000-7000-8000-0000000000e5",
            home.join(".codex-z"),
        ),
        (
            F,
            "01f0f000-0000-7000-8000-0000000000f6",
            home.join(".claude-a"),
        ),
        (G, "01a0a000-0000-7000-8000-0000000000a7", codex_c.clone()),
        (H, "01c0c000-0000-7000-8000-0000000000c8", codex_c.clone()),
    ];
    for (n, conv, store) in &cases {
        let s = add_codex(&mut w, *n, "acct-c");
        if *n == G {
            s.cwd = None;
            s.start_cwd = None;
        }
        if *n == H {
            let secret = home.join("work/secret/deep").display().to_string();
            s.cwd = Some(secret.clone());
            s.start_cwd = Some(secret);
        }
        w.snap.conversations.push(conv_of(*n, conv, store, at));
    }
    let r = rig(w);
    assert_eq!(ids(&r.st.conversation_index()), [LAMP]);
}

#[test]
fn moas_own_agents_folder_isnt_listed() {
    let mut w = world();
    let at = earlier(&w.b);
    let store = w.b.home.join(".codex-c");
    let s = add_codex(&mut w, E, "acct-c");
    let own = "/d/moa/default/agent/x".to_string();
    s.cwd = Some(own.clone());
    s.start_cwd = Some(own);
    w.snap.conversations.push(conv_of(E, OTHER, &store, at));
    let r = w.load_with(Deps {
        inspect: no_agent,
        agent_dir: "/d/moa/default/agent".into(),
        ..Deps::default()
    });
    assert_eq!(ids(&r.st.conversation_index()), [LAMP]);
}

#[test]
fn resume_takes_a_codex_conversations_id() {
    for q in [LAMP, "01b0c000"] {
        let w = world();
        fs::create_dir_all(w.b.home.join("work/lantern")).unwrap();
        let mut r = ready_rig(w, Vec::new(), |_| {});
        let fx = launched(
            &mut r,
            Op::SessionResume {
                q: q.into(),
                bg: false,
                account: None,
            },
            &[],
        );
        let (session, cmds) = the_open(&fx);
        assert_eq!(session, id(D), "{q}");
        let line = cmds[0].line();
        assert!(
            line.contains(&format!("/opt/codex resume {LAMP} ")),
            "{line}"
        );
        // Nothing was imported: the one session is still the one.
        let made = changes(&fx)
            .into_iter()
            .filter(|c| matches!(c, moa_core::change::Change::Conversation(_)))
            .count();
        assert_eq!(made, 0, "{fx:?}");
        assert_eq!(r.st.conversation_index().len(), 1);
    }
}

#[test]
fn a_row_resolves_to_its_own_kinds_session() {
    // Claude session A's conversation is recorded under the id the Codex conversation has,
    // and the Codex one is the newest.
    let mut w = world();
    let codex = w.b.home.join(".codex-c");
    let same = conv(A);
    w.snap.conversations.retain(|c| c.session_id != id(D));
    w.snap
        .conversations
        .push(conv_of(D, &same, &codex, UtcMs(earlier(&w.b).0 + 60_000)));
    let mut r = ready_rig(w, Vec::new(), |_| {});
    let a = store(&r.b, ".claude-a");
    let work = r.b.home.join("work/s1").display().to_string();
    let old = earlier(&r.b).0 / 60_000 - 10;
    told(
        &r.b,
        &mut r.st,
        vec![found(&a, &same, &work, "claude one", old)],
    );
    let rows = r.st.conversation_index();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].account, "acct-c");
    assert_eq!(rows[0].session, Some(r.st.handle_of(id(D))));
    // The id names two sessions, as it always has: `resume` says so and starts neither,
    // and never takes Claude's session A for the row.
    let fx = send(
        &r.b,
        &mut r.st,
        2,
        Op::SessionResume {
            q: same,
            account: None,
            bg: false,
        },
    );
    let said = refusal(&fx);
    assert!(said.starts_with("2 sessions match"), "{said}");
    assert!(!any_tmux(&fx), "{fx:?}");
}

#[test]
fn a_brain_with_only_codex_accounts_arms_no_scan_timer() {
    let toml: &'static str = Box::leak(RIG_TOML.replace("claude", "codex").into_boxed_str());
    let w = World::under(toml);
    let (_st, fx) = started_at(
        &w.b,
        toml,
        Deps {
            inspect: no_agent,
            ..Deps::default()
        },
        w.snap.clone(),
        w.b.now(),
    );
    assert!(timers(&fx, TimerKey::Conversations).is_empty(), "{fx:?}");
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::ScanConversations { .. })),
        "{fx:?}"
    );
}
