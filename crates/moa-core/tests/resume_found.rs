//! `resume` and `focus` of a conversation moa never saw: one the index of the brain's
//! conversations found, named by its id or the first 8 chars of it. It is imported as an
//! asleep session first, then resumed as any session is, on the account whose store holds
//! it. A known session's name still wins; an id start naming two conversations, and a
//! conversation whose folder or transcript is gone, are refused, and nothing is left behind.
//! Transcripts and folders are real files under the brain's temp home.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use moa_agents::claude::{find_transcript, project_slot};
use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, TmuxToken, handle_checked};
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, FoundConversation, Lifecycle, Location,
    Session, SessionId,
};
use moa_core::op::Op;
use moa_core::state::{Deps, State};
use moa_core::tmux::cmd::Cmd;
use moa_testkit::brain::TypicalBrain;

use common::*;

/// Brain `default`, opening with `acct-a`; `acct-b` is another Claude account of it. Nothing
/// is hidden: the brain's home is under `/tmp`, which is by default.
const TOML: &str = r#"
[brains.default]
folders = ["~/work"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-b]
kind = "claude"
store = "~/.claude-b"
launcher = "/opt/claude-b"

[conversations]
hide = []
"#;

/// Two conversations whose ids share their first 8 chars, [`PREFIX`].
const ID1: &str = "c1a2b3c4-0000-4000-8000-000000000001";
const ID2: &str = "c1a2b3c4-1111-4000-8000-000000000002";
const PREFIX: &str = "c1a2b3c4";
const TITLE1: &str = "fix the lantern";
const TITLE2: &str = "lantern docs";

/// The asleep session S moa knows, on its own conversation C in acct-a's store.
const S: &str = "00000000-0000-4000-8000-0000000000a1";
const C: &str = "c0000000-0000-4000-8000-0000000000a1";

fn s_id() -> SessionId {
    S.parse().unwrap()
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// `<store>/projects/<slot of folder>/<conv>.jsonl`, written.
fn write_transcript(store: &Path, folder: &Path, conv: &str) -> PathBuf {
    let dir = store.join("projects").join(project_slot(folder));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{conv}.jsonl"));
    fs::write(&file, "{\"type\":\"summary\",\"summary\":\"fake\"}\n").unwrap();
    file
}

/// What a scan of acct-b's store found of conversation `id` in `folder`, as the transcript
/// would be: the transcript itself is written only when `transcript`.
fn found(
    b: &TypicalBrain,
    id: &str,
    folder: &Path,
    title: &str,
    transcript: bool,
) -> FoundConversation {
    let store = b.home.join(".claude-b");
    let path = if transcript {
        write_transcript(&store, folder, id)
    } else {
        store
            .join("projects")
            .join(project_slot(folder))
            .join(format!("{id}.jsonl"))
    };
    FoundConversation {
        store,
        id: id.into(),
        folder: folder.to_path_buf(),
        title: title.into(),
        last_used: UtcMs(b.now().wall.0 - 60_000),
        transcript: path,
    }
}

/// S, asleep in `<home>/work/lantern` on conversation C, its transcript there, titled
/// `title`.
fn session_s(b: &TypicalBrain, title: &str) -> (Session, Conversation) {
    let lantern = b.home.join("work/lantern");
    fs::create_dir_all(&lantern).unwrap();
    let store = b.home.join(".claude-a");
    let transcript = write_transcript(&store, &lantern, C);
    let at = UtcMs(b.now().wall.0 - 3_600_000);
    let s = Session {
        id: s_id(),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some(shown(&lantern)),
        start_cwd: Some(shown(&lantern)),
        project_id: None,
        title: Some(title.into()),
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
    };
    let conv = Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: C.into(),
        session_id: s_id(),
        store_dir: Some(shown(&store)),
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: at,
        last_seen_at: at,
        transcript_path: Some(shown(&transcript)),
        transcript_present: None,
        transcript_checked_at: None,
    };
    (s, conv)
}

struct Rig {
    b: TypicalBrain,
    st: State,
    /// The typical brain's own sessions, which these tests leave alone.
    typical: usize,
}

impl Rig {
    /// The typical brain under [`TOML`], holding `sessions`, linked, drained and reconciled
    /// with no tabs listed.
    fn new(b: TypicalBrain, sessions: Vec<(Session, Conversation)>) -> Rig {
        Rig::under(TOML, b, sessions)
    }

    /// [`Rig::new`] under `toml`.
    fn under(toml: &str, b: TypicalBrain, sessions: Vec<(Session, Conversation)>) -> Rig {
        let deps = Deps {
            session_plugin: PathBuf::from(PLUGIN),
            home: b.home.clone(),
            transcript: find_transcript,
            is_dir: Path::is_dir,
            ..Deps::default()
        };
        let mut snap = b.snapshot();
        let typical = snap.sessions.len();
        for (s, c) in sessions {
            snap.sessions.push(s);
            snap.conversations.push(c);
        }
        let mut st = loaded_with(&b, toml, deps, snap);
        link_up(&b, &mut st);
        handle_checked(&mut st, Input::StartDrained, b.now());
        listed(&mut st, &b, &[], &[]);
        assert!(st.tmux().reconciled());
        Rig { b, st, typical }
    }

    /// What a scan found, told to the core.
    fn scanned(&mut self, rows: Vec<FoundConversation>) {
        handle_checked(&mut self.st, Input::Conversations(rows), self.b.now());
    }

    fn lantern(&self) -> PathBuf {
        self.b.home.join("work/lantern")
    }

    /// The sessions beside the typical brain's own.
    fn sessions(&self) -> usize {
        self.st.sessions().count() - self.typical
    }
}

/// A typical brain with `<home>/work/lantern` made.
fn brain() -> TypicalBrain {
    let b = TypicalBrain::new();
    fs::create_dir_all(b.home.join("work/lantern")).unwrap();
    b
}

/// Whether `fx` asks tmux a pane query.
fn queried(fx: &[Effect]) -> bool {
    fx.iter().any(|e| {
        matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Query(_)),
                ..
            }
        )
    })
}

fn any_tmux(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Tmux { .. }))
}

/// The argument after `flag` in `cmd`, the first time it comes.
fn after<'a>(cmd: &'a Cmd, flag: &str) -> &'a str {
    let argv = cmd.argv();
    let at = argv.iter().position(|a| a == flag).unwrap();
    &argv[at + 1]
}

/// The one reply in `fx`, which is a refusal: its text.
fn refusal(fx: &[Effect]) -> String {
    match replies(fx).as_slice() {
        [(_, Err(e))] => e.0.clone(),
        other => panic!("one refusal, got {other:?}"),
    }
}

/// The new session and conversation `fx` saves, the only ones it saves.
fn imported(fx: &[Effect]) -> (Session, Conversation) {
    let saved = changes(fx);
    let sessions: Vec<&Session> = saved
        .iter()
        .filter_map(|c| match c {
            Change::Session(s) => Some(s),
            _ => None,
        })
        .collect();
    let convs: Vec<&Conversation> = saved
        .iter()
        .filter_map(|c| match c {
            Change::Conversation(c) => Some(c),
            _ => None,
        })
        .collect();
    let ([s], [c]) = (sessions.as_slice(), convs.as_slice()) else {
        panic!("one session and one conversation, got {saved:?}");
    };
    ((*s).clone(), (*c).clone())
}

/// `op` on `r`, which imports conversation ID1 found in `<home>/work/lantern` on acct-b:
/// checks the import, then answers the pane query with no tabs and checks the launch
/// resumes ID1 there, on acct-b's store and launcher. The new session's id.
fn imports_then_launches(r: &mut Rig, op: Op) -> SessionId {
    let fx = send(&r.b, &mut r.st, 1, op);
    assert!(queried(&fx), "{fx:?}");
    assert!(replies(&fx).is_empty(), "{fx:?}");
    let (s, c) = imported(&fx);
    let lantern = shown(&r.lantern());
    let store = shown(&r.b.home.join(".claude-b"));
    let now = r.b.now().wall;
    assert_eq!(s.title.as_deref(), Some(TITLE1));
    assert_eq!(s.account.as_deref(), Some("acct-b"));
    assert_eq!(s.cwd.as_deref(), Some(lantern.as_str()));
    assert_eq!(s.start_cwd.as_deref(), Some(lantern.as_str()));
    assert_eq!(s.agent_kind, AgentKind::Claude);
    assert_eq!(s.created_at, now);
    assert_eq!(c.session_id, s.id);
    assert_eq!(c.conversation_id, ID1);
    assert_eq!(c.reason, ConversationReason::Import);
    assert_eq!(c.store_dir.as_deref(), Some(store.as_str()));
    let transcript =
        r.b.home
            .join(".claude-b/projects")
            .join(project_slot(&r.lantern()))
            .join(format!("{ID1}.jsonl"));
    assert_eq!(c.transcript_path, Some(shown(&transcript)));
    assert_eq!(c.transcript_present, Some(true));
    assert_eq!(r.sessions(), 1);

    let fx = listed(&mut r.st, &r.b, &[], &[]);
    let (id, cmds) = the_open(&fx);
    assert_eq!(id, s.id);
    let [cmd] = cmds else { panic!("{cmds:?}") };
    assert_eq!(after(cmd, "-c"), lantern);
    assert_eq!(after(cmd, "--resume"), ID1);
    assert_eq!(after(cmd, "--name"), TITLE1);
    assert!(
        cmd.argv().contains(&format!("CLAUDE_CONFIG_DIR={store}")),
        "{:?}",
        cmd.argv()
    );
    assert!(
        cmd.argv().contains(&"/opt/claude-b".to_string()),
        "{:?}",
        cmd.argv()
    );
    // The launch woke it, as any resume does.
    let woken = r.st.session(id).unwrap();
    assert_eq!(woken.lifecycle, Lifecycle::Live);
    assert_eq!(woken.asleep_at, None);
    id
}

#[test]
fn resume_by_conversation_id_imports_then_resumes() {
    let b = brain();
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, true);
    let mut r = Rig::new(b, Vec::new());
    r.scanned(vec![row]);
    let id = imports_then_launches(
        &mut r,
        Op::SessionResume {
            q: ID1.into(),
            bg: false,
        },
    );
    // The index knows it as that session now.
    let index = r.st.conversation_index();
    assert_eq!(index.len(), 1);
    assert_eq!(index[0].session, Some(r.st.handle_of(id)));
}

#[test]
fn an_8_char_prefix_works_too() {
    let b = brain();
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, true);
    let mut r = Rig::new(b, Vec::new());
    r.scanned(vec![row]);
    imports_then_launches(
        &mut r,
        Op::SessionResume {
            q: PREFIX.into(),
            bg: false,
        },
    );
}

#[test]
fn focus_by_conversation_id_does_the_same() {
    let b = brain();
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, true);
    let mut r = Rig::new(b, Vec::new());
    r.scanned(vec![row]);
    imports_then_launches(&mut r, Op::SessionFocus { q: ID1.into() });
}

#[test]
fn a_conversation_already_a_session_resumes_that_session() {
    for q in [C, &C[..8]] {
        let b = brain();
        let (s, conv) = session_s(&b, "boards");
        // The scan finds S's own conversation C, in acct-a's store.
        let mut row = found(&b, C, &b.home.join("work/lantern"), TITLE1, false);
        row.store = b.home.join(".claude-a");
        row.transcript = PathBuf::from(conv.transcript_path.clone().unwrap());
        let mut r = Rig::new(b, vec![(s, conv)]);
        r.scanned(vec![row]);
        let index = r.st.conversation_index();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].session, Some(r.st.handle_of(s_id())));

        let fx = send(
            &r.b,
            &mut r.st,
            1,
            Op::SessionResume {
                q: q.into(),
                bg: false,
            },
        );
        assert!(queried(&fx), "{fx:?}");
        assert!(changes(&fx).is_empty(), "{fx:?}");
        let fx = listed(&mut r.st, &r.b, &[], &[]);
        let (id, cmds) = the_open(&fx);
        assert_eq!(id, s_id());
        assert_eq!(after(&cmds[0], "--resume"), C);
        // No second session, nor a second row for its conversation.
        assert_eq!(r.sessions(), 1);
        assert!(
            changes(&fx).iter().all(|c| match c {
                Change::Session(s) => s.id == s_id(),
                Change::Conversation(c) => c.session_id == s_id(),
                _ => true,
            }),
            "{fx:?}"
        );
    }
}

#[test]
fn an_ambiguous_prefix_is_refused_naming_both() {
    let b = brain();
    let lantern = b.home.join("work/lantern");
    let rows = vec![
        found(&b, ID1, &lantern, TITLE1, true),
        found(&b, ID2, &lantern, TITLE2, true),
    ];
    let mut r = Rig::new(b, Vec::new());
    r.scanned(rows);
    for (req, op) in [
        (
            1,
            Op::SessionResume {
                q: PREFIX.into(),
                bg: false,
            },
        ),
        (2, Op::SessionFocus { q: PREFIX.into() }),
    ] {
        let fx = send(&r.b, &mut r.st, req, op);
        let text = refusal(&fx);
        for want in [ID1, ID2, TITLE1, TITLE2] {
            assert!(text.contains(want), "{want} in {text}");
        }
        assert!(!any_tmux(&fx), "{fx:?}");
        assert!(changes(&fx).is_empty(), "{fx:?}");
        assert_eq!(r.sessions(), 0);
    }
}

#[test]
fn a_missing_folder_or_transcript_is_refused_and_leaves_nothing() {
    // The folder is gone; its transcript is there.
    let b = brain();
    let gone = b.home.join("work/gone");
    let row = found(&b, ID1, &gone, TITLE1, true);
    let mut r = Rig::new(b, Vec::new());
    r.scanned(vec![row]);
    let fx = send(
        &r.b,
        &mut r.st,
        1,
        Op::SessionResume {
            q: ID1.into(),
            bg: false,
        },
    );
    let text = refusal(&fx);
    assert!(text.contains("is gone"), "{text}");
    assert!(text.contains(&shown(&gone)), "{text}");
    assert!(!any_tmux(&fx), "{fx:?}");
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(r.sessions(), 0);

    // The folder is there; its transcript is gone.
    let b = brain();
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, false);
    let mut r = Rig::new(b, Vec::new());
    r.scanned(vec![row]);
    for (req, op) in [
        (
            1,
            Op::SessionResume {
                q: ID1.into(),
                bg: false,
            },
        ),
        (2, Op::SessionFocus { q: ID1.into() }),
    ] {
        let fx = send(&r.b, &mut r.st, req, op);
        let text = refusal(&fx);
        assert!(text.contains("acct-b"), "{text}");
        assert!(text.contains("can't be resumed"), "{text}");
        assert!(!any_tmux(&fx), "{fx:?}");
        assert!(changes(&fx).is_empty(), "{fx:?}");
        assert_eq!(r.sessions(), 0);
    }
}

#[test]
fn a_known_session_name_still_wins() {
    let b = brain();
    // S's title is ID1's first 8 chars: `resume c1a2b3c4` names S.
    let (s, conv) = session_s(&b, &format!("{PREFIX} boards"));
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, true);
    let mut r = Rig::new(b, vec![(s, conv)]);
    r.scanned(vec![row]);
    let fx = send(
        &r.b,
        &mut r.st,
        1,
        Op::SessionResume {
            q: PREFIX.into(),
            bg: false,
        },
    );
    assert!(queried(&fx), "{fx:?}");
    assert!(changes(&fx).is_empty(), "{fx:?}");
    let fx = listed(&mut r.st, &r.b, &[], &[]);
    let (id, cmds) = the_open(&fx);
    assert_eq!(id, s_id());
    assert_eq!(after(&cmds[0], "--resume"), C);
    assert_eq!(r.sessions(), 1);
    assert_eq!(r.st.conversation_index()[0].session, None);
}

#[test]
fn a_found_conversation_in_a_codex_accounts_store_is_not_resumable() {
    // The index lists Claude accounts' conversations only, so a row in the store of an
    // account that is Codex's is never offered to `resume`: it's as if moa never saw it.
    let b = brain();
    let row = found(&b, ID1, &b.home.join("work/lantern"), TITLE1, true);
    let toml = TOML.replace(
        "[accounts.acct-b]\nkind = \"claude\"",
        "[accounts.acct-b]\nkind = \"codex\"",
    );
    assert_ne!(toml, TOML);
    let mut r = Rig::under(&toml, b, Vec::new());
    r.scanned(vec![row]);
    let op = Op::SessionResume {
        q: ID1.into(),
        bg: false,
    };
    let fx = send(&r.b, &mut r.st, 1, op);
    assert_eq!(refusal(&fx), format!("no session matches '{ID1}'"));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(!any_tmux(&fx), "{fx:?}");
    assert_eq!(r.sessions(), 0);
}
