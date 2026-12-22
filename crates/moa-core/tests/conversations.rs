//! The index of the brain's Claude conversations: the core asks for a scan of its Claude
//! accounts' stores at start and every 30 s, keeps what the scan found in memory, and lists
//! only what this brain may: a configured Claude account's store, a folder the account routes
//! here, and no hidden folder. The folders are made up and never touched: the index reads
//! no disk.

mod common;

use std::path::{Path, PathBuf};

use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::config::{BrainName, Config, ConversationsConfig};
use moa_core::conversations::{Found, IndexRow, SCAN_EVERY_MS, find, search};
use moa_core::effect::{Effect, Input, Publish, TimerKey, handle_checked};
use moa_core::model::{AgentKind, Conversation, ConversationReason, FoundConversation};
use moa_core::publish::Topic;
use moa_core::state::{Deps, State};
use moa_core::{Now, config_reload::Unread};
use moa_testkit::brain::TypicalBrain;

use common::*;

/// Brain `default` beside a `work` brain. `acct-a` sends everything to `work` but `/mine`;
/// `acct-b` is limited to `/w`; `acct-x` is a Codex account.
const TOML: &str = r#"
[brains.default]

[brains.work]
folders = ["/office"]

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
brain = "work"
except = ["/mine"]

[accounts.acct-b]
kind = "claude"
store = "~/.claude-b"
only = ["/w"]

[accounts.acct-x]
kind = "codex"
store = "~/.codex-x"
"#;

/// One Claude account with no limits: every folder is this brain's.
const OPEN: &str = r#"
[accounts.acct-o]
kind = "claude"
store = "~/.claude-o"
"#;

/// moa's own agent runs in `/d/moa/default/agent`: no brain's `agent` folder is listed.
fn deps(b: &TypicalBrain) -> Deps {
    Deps {
        session_plugin: PathBuf::from(PLUGIN),
        home: b.home.clone(),
        agent_dir: PathBuf::from("/d/moa/default/agent"),
        ..Deps::default()
    }
}

/// The typical brain under `toml`, and what its start said.
fn start(toml: &str) -> (TypicalBrain, State, Vec<Effect>) {
    let b = TypicalBrain::new();
    let (st, fx) = started_at(&b, toml, deps(&b), b.snapshot(), b.now());
    (b, st, fx)
}

/// `ms` after the typical now.
fn later(b: &TypicalBrain, ms: i64) -> Now {
    at(UtcMs(b.now().wall.0 + ms))
}

/// The scans asked for in `fx`.
fn scans(fx: &[Effect]) -> Vec<Vec<PathBuf>> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::ScanConversations { stores } => Some(stores.clone()),
            _ => None,
        })
        .collect()
}

/// The models published in `fx`.
fn models(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Publish(Publish::Model(_))))
        .count()
}

thread_local! {
    /// The folders `counted` was asked for.
    static CANONICAL_CALLS: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The shell's canonical form, counted: `Deps.canonical` is a `fn`, so the count is a static.
fn counted(p: &Path) -> PathBuf {
    CANONICAL_CALLS.with(|c| c.borrow_mut().push(p.to_path_buf()));
    p.to_path_buf()
}

#[test]
fn each_conversations_folder_is_made_canonical_once() {
    let b = TypicalBrain::new();
    let toml = OPEN;
    let (mut st, _) = started_at(
        &b,
        toml,
        Deps {
            canonical: counted,
            ..deps(&b)
        },
        b.snapshot(),
        b.now(),
    );
    let o = store(&b, ".claude-o");
    told(
        &b,
        &mut st,
        vec![
            found(&o, "one", "/f/one", "one", 5),
            found(&o, "two", "/f/two", "two", 6),
        ],
    );
    CANONICAL_CALLS.with(|c| c.borrow_mut().clear());
    assert_eq!(ids(&st.conversation_index()), ["two", "one"]);
    let calls = CANONICAL_CALLS.with(|c| c.borrow().clone());
    for folder in ["/f/one", "/f/two"] {
        let n = calls
            .iter()
            .filter(|p| p.as_path() == Path::new(folder))
            .count();
        assert_eq!(n, 1, "{folder}: {calls:?}");
    }
}

#[test]
fn startup_scans_at_once_then_every_30s() {
    let (b, mut st, fx) = start(TOML);
    let claude = vec![store(&b, ".claude-a"), store(&b, ".claude-b")];
    assert_eq!(scans(&fx), std::slice::from_ref(&claude), "{fx:?}");
    let armed = UtcMs(b.now().wall.0 + SCAN_EVERY_MS);
    assert_eq!(
        timers(&fx, TimerKey::Conversations),
        [&Effect::SetTimer {
            key: TimerKey::Conversations,
            at: armed
        }]
    );
    assert_eq!(SCAN_EVERY_MS, 30_000);

    // The timer fires: another scan, and the timer again.
    let fx = handle_checked(
        &mut st,
        Input::Timer(TimerKey::Conversations),
        later(&b, SCAN_EVERY_MS),
    );
    assert_eq!(scans(&fx), [claude]);
    assert_eq!(
        timers(&fx, TimerKey::Conversations),
        [&Effect::SetTimer {
            key: TimerKey::Conversations,
            at: UtcMs(armed.0 + SCAN_EVERY_MS)
        }]
    );
}

#[test]
fn the_scan_reads_no_saved_state_and_runs_at_once() {
    let scan = Effect::ScanConversations { stores: Vec::new() };
    assert!(scan.runs_at_once());
    assert!(!scan.is_heard());
}

#[test]
fn other_inputs_ask_for_no_scan() {
    let (b, mut st, _) = start(TOML);
    let fx = told(&b, &mut st, Vec::new());
    assert!(scans(&fx).is_empty());
    assert!(timers(&fx, TimerKey::Conversations).is_empty());
}

#[test]
fn a_reload_arms_the_scan_again() {
    let (b, mut st, _) = start(TOML);
    let fx = handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(b.snapshot()),
            refuse_writes: None,
        },
        later(&b, 1_000),
    );
    assert_eq!(
        timers(&fx, TimerKey::Conversations),
        [&Effect::SetTimer {
            key: TimerKey::Conversations,
            at: UtcMs(b.now().wall.0 + 1_000 + SCAN_EVERY_MS)
        }]
    );
}

#[test]
fn a_config_change_changes_the_stores_scanned() {
    let (b, mut st, _) = start(TOML);
    let toml = r#"
[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"

[accounts.acct-c]
kind = "claude"
store = "~/.claude-c"
"#;
    let config = Config::parse(toml, &b.home).unwrap();
    let now = later(&b, 1_000);
    let fx = handle_checked(&mut st, Input::Config(Ok(config)), now.clone());
    // At once, and the timer from now.
    let new = vec![store(&b, ".claude-a"), store(&b, ".claude-c")];
    assert_eq!(scans(&fx), std::slice::from_ref(&new), "{fx:?}");
    assert_eq!(
        timers(&fx, TimerKey::Conversations),
        [&Effect::SetTimer {
            key: TimerKey::Conversations,
            at: UtcMs(now.wall.0 + SCAN_EVERY_MS)
        }]
    );
    let fx = handle_checked(
        &mut st,
        Input::Timer(TimerKey::Conversations),
        later(&b, 1_000 + SCAN_EVERY_MS),
    );
    assert_eq!(scans(&fx), [new]);
}

#[test]
fn a_config_change_that_keeps_the_stores_asks_no_scan() {
    let (b, mut st, _) = start(TOML);
    let toml = TOML.replace("only = [\"/w\"]", "only = [\"/w\", \"/v\"]");
    let config = Config::parse(&toml, &b.home).unwrap();
    let fx = handle_checked(&mut st, Input::Config(Ok(config)), later(&b, 1_000));
    assert!(fx.iter().any(|e| matches!(e, Effect::Log(_))), "{fx:?}");
    assert!(scans(&fx).is_empty(), "{fx:?}");
    assert!(timers(&fx, TimerKey::Conversations).is_empty());
}

#[test]
fn a_brain_with_no_claude_account_scans_nothing_and_never_wakes_for_it() {
    let codex = OPEN.replace("claude", "codex");
    let (b, mut st, fx) = start(&codex);
    assert!(scans(&fx).is_empty(), "{fx:?}");
    assert!(timers(&fx, TimerKey::Conversations).is_empty(), "{fx:?}");
    let reload = Input::Reload {
        snapshot: Box::new(b.snapshot()),
        refuse_writes: None,
    };
    let fx = handle_checked(&mut st, reload, later(&b, 1_000));
    assert!(timers(&fx, TimerKey::Conversations).is_empty(), "{fx:?}");

    // A Claude account comes: its store is scanned at once, and every 30 s after.
    let config = Config::parse(OPEN, &b.home).unwrap();
    let fx = handle_checked(&mut st, Input::Config(Ok(config)), later(&b, 2_000));
    assert_eq!(scans(&fx), [vec![store(&b, ".claude-o")]]);
    assert_eq!(timers(&fx, TimerKey::Conversations).len(), 1);

    // It goes: the timer goes with it.
    let config = Config::parse(&codex, &b.home).unwrap();
    let fx = handle_checked(&mut st, Input::Config(Ok(config)), later(&b, 3_000));
    assert!(scans(&fx).is_empty(), "{fx:?}");
    assert_eq!(
        timers(&fx, TimerKey::Conversations),
        [&Effect::CancelTimer(TimerKey::Conversations)]
    );
    // A tick already due scans nothing and arms nothing.
    let fx = handle_checked(
        &mut st,
        Input::Timer(TimerKey::Conversations),
        later(&b, 4_000),
    );
    assert!(scans(&fx).is_empty(), "{fx:?}");
    assert!(timers(&fx, TimerKey::Conversations).is_empty(), "{fx:?}");
}

#[test]
fn only_this_brains_accounts_and_folders_are_listed() {
    let (b, mut st, _) = start(TOML);
    let a = store(&b, ".claude-a");
    let bb = store(&b, ".claude-b");
    told(
        &b,
        &mut st,
        vec![
            // acct-a's except folder isn't work's: it comes home.
            found(&a, "a-mine", "/mine/lantern", "lantern", 5),
            // Everything else of acct-a goes to work.
            found(&a, "a-office", "/office/q", "office", 6),
            found(&a, "a-anywhere", "/anywhere", "anywhere", 7),
            // acct-b, inside its only folder and outside it.
            found(&bb, "b-w", "/w/r", "in w", 8),
            found(&bb, "b-out", "/elsewhere/s", "out of w", 9),
            // A store moa.toml doesn't list, and a Codex account's.
            found(&store(&b, ".claude-z"), "z", "/w/t", "unlisted", 10),
            found(&store(&b, ".codex-x"), "x", "/w/u", "codex", 11),
        ],
    );
    let rows = st.conversation_index();
    assert_eq!(ids(&rows), ["b-w", "a-mine"]);
    let row = &rows[0];
    assert_eq!(
        row,
        &IndexRow {
            id: "b-w".into(),
            account: "acct-b".into(),
            folder: "/w/r".into(),
            title: "in w".into(),
            last_used: UtcMs(8 * 60_000),
            transcript: bb.join("projects/-w-r/b-w.jsonl").display().to_string(),
            store: bb.display().to_string(),
            session: None,
        }
    );
}

/// An account with no `brain` belongs to whichever brain opens it, and a listing has no
/// opener: as the hook routes a session started outside moa, its conversations are
/// `default`'s, whichever brain owns the folder. Another brain lists one only when it has a
/// session on it.
#[test]
fn an_open_accounts_conversations_are_defaults_unless_another_brain_holds_them() {
    const TWO: &str = r#"
[brains.default]

[brains.work]
folders = ["/office"]

[accounts.acct-o]
kind = "claude"
store = "~/.claude-o"
"#;
    let listed = |brain: &str| {
        let b = TypicalBrain::new();
        let snap = b.snapshot();
        let held = snap
            .conversations
            .iter()
            .find(|c| c.agent_kind == AgentKind::Claude)
            .map(|c| c.conversation_id.clone())
            .expect("the typical brain has a Claude conversation");
        let config = Config::parse(TWO, &b.home).unwrap();
        let name = BrainName::parse(brain).unwrap();
        let mut st = State::new(name, config).with_deps(deps(&b));
        handle_checked(&mut st, Input::Startup(Box::new(snap)), b.now());
        let o = store(&b, ".claude-o");
        told(
            &b,
            &mut st,
            vec![
                found(&o, &held, "/office/held", "t", 3),
                found(&o, "office", "/office/q", "t", 1),
                found(&o, "home", "/p/x", "t", 2),
            ],
        );
        let rows = st.conversation_index();
        rows.into_iter()
            .map(|r| if r.id == held { "held".into() } else { r.id })
            .collect::<Vec<_>>()
    };
    // The typical brain's sessions are loaded into each, so each holds `held`.
    assert_eq!(listed("default"), ["held", "home", "office"]);
    assert_eq!(listed("work"), ["held"]);
}

#[test]
fn newest_first_and_a_tie_goes_to_the_greater_id() {
    let (b, mut st, _) = start(OPEN);
    let o = store(&b, ".claude-o");
    told(
        &b,
        &mut st,
        vec![
            found(&o, "aaa", "/p/1", "one", 5),
            found(&o, "ccc", "/p/2", "two", 9),
            found(&o, "bbb", "/p/3", "three", 9),
        ],
    );
    assert_eq!(ids(&st.conversation_index()), ["ccc", "bbb", "aaa"]);
}

#[test]
fn one_id_twice_is_listed_once_newest_wins() {
    let (b, mut st, _) = start(TOML);
    let a = store(&b, ".claude-a");
    let bb = store(&b, ".claude-b");
    told(
        &b,
        &mut st,
        vec![
            found(&a, "same", "/mine/old", "old", 5),
            found(&bb, "same", "/w/new", "new", 9),
            // Newer still, but not this brain's: it doesn't hide the one that is.
            found(&a, "same", "/office/other", "other", 12),
        ],
    );
    let rows = st.conversation_index();
    assert_eq!(ids(&rows), ["same"]);
    assert_eq!(rows[0].account, "acct-b");
    assert_eq!(rows[0].folder, "/w/new");
    assert_eq!(rows[0].title, "new");
}

#[test]
fn an_untitled_conversation_is_named_after_its_folder() {
    let (b, mut st, _) = start(OPEN);
    let o = store(&b, ".claude-o");
    told(
        &b,
        &mut st,
        vec![
            found(&o, "u1", "/p/lantern", "", 5),
            found(&o, "u2", "/", "", 4),
        ],
    );
    let rows = st.conversation_index();
    assert_eq!(rows[0].title, "lantern");
    assert_eq!(rows[1].title, "/");
}

#[test]
fn hidden_folders_are_out_by_default_and_hide_can_be_emptied() {
    let rows = |toml: &str| {
        let (b, mut st, _) = start(toml);
        let o = store(&b, ".claude-o");
        told(
            &b,
            &mut st,
            vec![
                found(&o, "tmp", "/tmp/x", "t", 1),
                found(&o, "ptmp", "/private/tmp/x", "t", 2),
                found(&o, "vf", "/var/folders/ab/T/x", "t", 3),
                found(&o, "pvf", "/private/var/folders/ab/x", "t", 4),
                // Component-wise: `/tmpfoo` isn't under `/tmp`.
                found(&o, "tmpfoo", "/tmpfoo", "t", 5),
                found(&o, "p", "/p/x", "t", 6),
            ],
        );
        st.conversation_index()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(OPEN), ["p", "tmpfoo"]);
    assert_eq!(
        rows(&format!("{OPEN}\n[conversations]\nhide = []\n")),
        ["p", "tmpfoo", "pvf", "vf", "ptmp", "tmp"]
    );
    assert_eq!(
        rows(&format!("{OPEN}\n[conversations]\nhide = [\"/p\"]\n")),
        ["tmpfoo", "pvf", "vf", "ptmp", "tmp"]
    );
}

/// moa's own agents' conversations (its console, in any brain: `<data>/<brain>/agent`) are
/// never listed, whatever `hide` says: they are moa's, not the user's.
#[test]
fn moas_own_agent_conversations_are_never_listed() {
    let rows = |toml: &str| {
        let (b, mut st, _) = start(toml);
        let o = store(&b, ".claude-o");
        told(
            &b,
            &mut st,
            vec![
                found(&o, "own", "/d/moa/default/agent", "t", 1),
                found(&o, "work", "/d/moa/work/agent", "t", 2),
                found(&o, "deeper", "/d/moa/default/agent/x", "t", 3),
                // Component-wise: `/d/moax` isn't under `/d/moa`.
                found(&o, "beside", "/d/moax/default/agent", "t", 4),
                // Only a brain's `agent` folder: not the brain's folder, nor moa's data.
                found(&o, "brain", "/d/moa/default", "t", 6),
                found(&o, "agents", "/d/moa/default/agents", "t", 7),
                found(&o, "p", "/p/x", "t", 5),
            ],
        );
        st.conversation_index()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    let shown = ["agents", "brain", "p", "beside"];
    assert_eq!(rows(OPEN), shown);
    assert_eq!(
        rows(&format!("{OPEN}\n[conversations]\nhide = []\n")),
        shown
    );
}

#[test]
fn the_hidden_folders_default_and_must_be_absolute() {
    let home = Path::new("/h");
    let hide = |text: &str| Config::parse(text, home).map(|c| c.conversations.hide);
    let default: Vec<PathBuf> = [
        "/tmp",
        "/private/tmp",
        "/var/folders",
        "/private/var/folders",
    ]
    .map(PathBuf::from)
    .to_vec();
    assert_eq!(hide("").unwrap(), default);
    assert_eq!(ConversationsConfig::default().hide, default);
    assert_eq!(Config::default().conversations.hide, default);
    assert_eq!(hide("[conversations]\n").unwrap(), default);
    assert_eq!(
        hide("[conversations]\nhide = []").unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(
        hide("[conversations]\nhide = [\"~/scratch\", \"/s\"]").unwrap(),
        [PathBuf::from("/h/scratch"), PathBuf::from("/s")]
    );
    for bad in [
        "[conversations]\nhide = [\"scratch\"]",
        "[conversations]\nhide = [\"\"]",
        "[conversations]\nhide = [\"/a/../b\"]",
        "[conversations]\nhide = \"/tmp\"",
        "[conversations]\nshow = []",
    ] {
        let e = hide(bad).unwrap_err();
        assert!(e.0.starts_with("moa.toml"), "{bad}: {e}");
    }
    let e = hide("[conversations]\nhide = [\"scratch\"]").unwrap_err();
    assert!(e.0.contains("conversations"), "{e}");
    // A misspelt table is caught, as for the others.
    let e = hide("[conversation]\nhide = []").unwrap_err();
    assert!(e.0.contains("[conversations]"), "{e}");
}

#[test]
fn the_hidden_folders_are_kept_as_written() {
    // Canonical, `/tmp` would become `/private/tmp` on some systems, and a transcript's
    // `/tmp` folder would no longer be hidden: both spellings are listed instead.
    let mut config = Config::parse("[conversations]\nhide = [\"/tmp\"]", Path::new("/h")).unwrap();
    config.canonicalize_with(|p| Path::new("/canonical").join(p.strip_prefix("/").unwrap()));
    assert_eq!(config.conversations.hide, [PathBuf::from("/tmp")]);
}

#[test]
fn a_conversation_moa_has_carries_its_session_handle() {
    let b = TypicalBrain::new();
    let snap = b.snapshot();
    let held: Conversation = snap
        .conversations
        .iter()
        .find(|c| c.agent_kind == AgentKind::Claude)
        .cloned()
        .expect("the typical brain has a Claude conversation");
    let (mut st, _) = started_at(&b, TOML, deps(&b), snap, b.now());
    let bb = store(&b, ".claude-b");
    told(
        &b,
        &mut st,
        vec![
            found(&bb, &held.conversation_id, "/w/held", "held", 9),
            found(&bb, "not-held", "/w/free", "free", 8),
        ],
    );
    let rows = st.conversation_index();
    assert_eq!(ids(&rows), [held.conversation_id.as_str(), "not-held"]);
    assert_eq!(rows[0].session, Some(st.handle_of(held.session_id)));
    assert_eq!(rows[1].session, None);
}

#[test]
fn a_conversation_change_can_change_the_index() {
    let c = Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: "c".into(),
        session_id: "00000000-0000-4000-8000-0000000000a1".parse().unwrap(),
        store_dir: None,
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: UtcMs(1),
        last_seen_at: UtcMs(1),
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    };
    assert!(
        Change::Conversation(c)
            .topics()
            .contains(&Topic::Conversations)
    );
}

#[test]
fn the_topic_is_published_only_when_the_index_changes() {
    let (b, mut st, fx) = start(TOML);
    // The start publishes every topic, the index empty.
    assert!(
        st.model().topics[&Topic::Conversations].is_empty(),
        "{fx:?}"
    );
    let bb = store(&b, ".claude-b");
    let scan = vec![found(&bb, "b-w", "/w/r", "in w", 8)];

    let fx = told(&b, &mut st, scan.clone());
    assert_eq!(models(&fx), 1, "{fx:?}");
    let rows = st.model().topics[&Topic::Conversations].clone();
    assert_eq!(rows.keys().collect::<Vec<_>>(), ["b-w"]);
    assert_eq!(rows["b-w"]["key"], "b-w");
    assert_eq!(rows["b-w"]["account"], "acct-b");
    assert_eq!(rows["b-w"]["title"], "in w");
    assert_eq!(rows["b-w"]["last_used"], 8 * 60_000);
    assert!(rows["b-w"]["session"].is_null());

    // The same scan again: nothing new to tell.
    assert_eq!(models(&told(&b, &mut st, scan.clone())), 0);
    // A scan that found more, none of it this brain's: the index is the same.
    let mut more = scan.clone();
    more.push(found(&bb, "b-out", "/elsewhere", "out", 9));
    assert_eq!(models(&told(&b, &mut st, more)), 0);
    // A scan that found less: it's gone.
    let fx = told(&b, &mut st, Vec::new());
    assert_eq!(models(&fx), 1);
    assert!(st.model().topics[&Topic::Conversations].is_empty());
}

#[test]
fn a_config_change_republishes_the_index() {
    let (b, mut st, _) = start(TOML);
    let bb = store(&b, ".claude-b");
    told(&b, &mut st, vec![found(&bb, "b-w", "/w/r", "in w", 8)]);
    // acct-b goes: its conversations are no longer this brain's.
    let config = Config::parse(OPEN, &b.home).unwrap();
    handle_checked(&mut st, Input::Config(Ok(config)), later(&b, 1_000));
    assert!(st.model().topics[&Topic::Conversations].is_empty());
    assert!(st.conversation_index().is_empty());
    // A config that can't be had changes nothing.
    let fx = handle_checked(&mut st, Input::Config(Err(Unread::Gone)), later(&b, 2_000));
    assert!(scans(&fx).is_empty());
}

fn row(id: &str, title: &str, folder: &str) -> IndexRow {
    IndexRow {
        id: id.into(),
        account: "acct".into(),
        folder: folder.into(),
        title: title.into(),
        last_used: UtcMs(0),
        transcript: format!("/s/projects/x/{id}.jsonl"),
        store: "/s".into(),
        session: None,
    }
}

fn words(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

#[test]
fn search_needs_every_word() {
    let rows = vec![
        row("1", "Scraper login flow", "/w/crawler"),
        row("2", "login page", "/w/site"),
        row("3", "fix the build", "/w/scraper"),
    ];
    let hit = |w: &[&str]| -> Vec<String> {
        search(&rows, &words(w))
            .into_iter()
            .map(|r| r.id.clone())
            .collect()
    };
    assert_eq!(hit(&[]), ["1", "2", "3"]);
    assert_eq!(hit(&["login"]), ["1", "2"]);
    assert_eq!(hit(&["LOGIN", "scraper"]), ["1"]);
    // A word may match the folder, another the title.
    assert_eq!(hit(&["scraper", "build"]), ["3"]);
    assert_eq!(hit(&["crawler", "flow"]), ["1"]);
    assert_eq!(hit(&["login", "nowhere"]), Vec::<String>::new());
}

#[test]
fn find_by_id_or_8_char_prefix() {
    let rows = vec![
        row("abcdef01-1111", "one", "/w"),
        row("abcdef01-2222", "two", "/w"),
        row("12345678-aaaa", "three", "/w"),
        row("12345678-aaaa-more", "four", "/w"),
    ];
    let one = |q: &str| match find(&rows, q) {
        Found::One(r) => r.id.clone(),
        other => panic!("{q}: {other:?}"),
    };
    // An exact id wins over the longer one it is a prefix of.
    assert_eq!(one("12345678-aaaa"), "12345678-aaaa");
    assert_eq!(one("12345678-aaaa-m"), "12345678-aaaa-more");
    assert_eq!(one("abcdef01-1"), "abcdef01-1111");
    match find(&rows, "abcdef01") {
        Found::Many(m) => assert_eq!(
            m.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["abcdef01-1111", "abcdef01-2222"]
        ),
        other => panic!("{other:?}"),
    }
    // Seven chars is too short to be a prefix, even of one id.
    assert!(matches!(find(&rows, "1234567"), Found::None));
    assert!(matches!(find(&rows, "abcdef0"), Found::None));
    assert!(matches!(find(&rows, ""), Found::None));
    assert!(matches!(find(&rows, "99999999"), Found::None));
}

// ---------- `moactl conversations` ----------

/// `moactl conversations WORDS…`, as request 7: its answer.
fn conversations(b: &TypicalBrain, st: &mut State, w: &[&str]) -> moa_core::op::Done {
    let op = moa_core::op::Op::Conversations { words: words(w) };
    match &replies(&send(b, st, 7, op))[..] {
        [(_, Ok(done))] => done.clone(),
        other => panic!("not one answer: {other:?}"),
    }
}

/// `found`, last used `minutes` before the typical now.
fn found_ago(
    b: &TypicalBrain,
    store: &Path,
    id: &str,
    folder: &str,
    title: &str,
    minutes: i64,
) -> FoundConversation {
    FoundConversation {
        last_used: UtcMs(b.now().wall.0 - minutes * 60_000),
        ..found(store, id, folder, title, 0)
    }
}

#[test]
fn conversations_lists_newest_first_and_filters_by_words() {
    let (b, mut st, _) = start(OPEN);
    let o = store(&b, ".claude-o");
    told(
        &b,
        &mut st,
        vec![
            found_ago(&b, &o, "11111111-aaaa", "/w/site", "login page", 90),
            found_ago(
                &b,
                &o,
                "22222222-bbbb",
                "/w/crawler",
                "Scraper login flow",
                5,
            ),
            found_ago(
                &b,
                &o,
                "33333333-cccc",
                "/w/scraper",
                "fix the build",
                3 * 24 * 60,
            ),
        ],
    );
    let all = conversations(&b, &mut st, &[]);
    assert_eq!(
        all.text,
        "22222222  5m  Scraper login flow · /w/crawler · acct-o\n\
         11111111  1h  login page · /w/site · acct-o\n\
         33333333  3d  fix the build · /w/scraper · acct-o"
    );
    let rows: Vec<IndexRow> = serde_json::from_value(all.data).unwrap();
    assert_eq!(rows, st.conversation_index());

    let some = conversations(&b, &mut st, &["scraper", "LOGIN"]);
    assert_eq!(
        some.text,
        "22222222  5m  Scraper login flow · /w/crawler · acct-o"
    );
    let rows: Vec<IndexRow> = serde_json::from_value(some.data).unwrap();
    assert_eq!(ids(&rows), ["22222222-bbbb"]);
}

#[test]
fn conversations_says_when_nothing_matches() {
    let (b, mut st, _) = start(OPEN);
    // Nothing found yet.
    let none = conversations(&b, &mut st, &[]);
    assert_eq!(none.text, "no conversation matches");
    assert_eq!(none.data, serde_json::json!([]));

    let o = store(&b, ".claude-o");
    told(&b, &mut st, vec![found_ago(&b, &o, "1", "/w/a", "one", 1)]);
    let none = conversations(&b, &mut st, &["nowhere"]);
    assert_eq!(none.text, "no conversation matches");
    assert_eq!(none.data, serde_json::json!([]));
    // A short id is shown whole.
    assert_eq!(
        conversations(&b, &mut st, &[]).text,
        "1  1m  one · /w/a · acct-o"
    );
}

#[test]
fn conversations_marks_one_that_is_a_session() {
    let b = TypicalBrain::new();
    let snap = b.snapshot();
    let held: Conversation = snap
        .conversations
        .iter()
        .find(|c| c.agent_kind == AgentKind::Claude)
        .cloned()
        .expect("the typical brain has a Claude conversation");
    let (mut st, _) = started_at(&b, OPEN, deps(&b), snap, b.now());
    let o = store(&b, ".claude-o");
    told(
        &b,
        &mut st,
        vec![
            found_ago(&b, &o, &held.conversation_id, "/w/held", "held", 2),
            found_ago(&b, &o, "not-held", "/w/free", "free", 4),
        ],
    );
    let short: String = held.conversation_id.chars().take(8).collect();
    let handle = st.handle_of(held.session_id);
    assert_eq!(
        conversations(&b, &mut st, &[]).text,
        format!(
            "{short}  2m  held · /w/held · acct-o · session {handle}\n\
             not-held  4m  free · /w/free · acct-o"
        )
    );
}

#[test]
fn conversations_shows_30_then_how_many_more() {
    let (b, mut st, _) = start(OPEN);
    let o = store(&b, ".claude-o");
    let rows = (0..32)
        .map(|n| found_ago(&b, &o, &format!("c{n:02}"), "/w/a", "t", n))
        .collect();
    told(&b, &mut st, rows);
    let done = conversations(&b, &mut st, &[]);
    let lines: Vec<&str> = done.text.lines().collect();
    assert_eq!(lines.len(), 31);
    assert_eq!(lines[0], "c00  0m  t · /w/a · acct-o");
    assert_eq!(lines[29], "c29  29m  t · /w/a · acct-o");
    assert_eq!(lines[30], "2 more");
    // The data has every row that matches.
    assert_eq!(done.data.as_array().unwrap().len(), 32);
}

#[test]
fn conversations_is_a_read() {
    let op = moa_core::op::Op::Conversations {
        words: words(&["a"]),
    };
    assert!(!op.writes());
    assert_eq!(op.method(), "conversations");
    assert!(moa_core::op::Op::METHODS.contains(&"conversations"));
}

/// A folder named with a newline, a tab, a colour and a terminal-title escape, and no title
/// to show instead: the row is still one clean line, the title falling back to the folder's
/// last part cleaned too, while the data keeps the folder as it is.
#[test]
fn conversations_prints_one_clean_line_per_row() {
    let (b, mut st, _) = start(OPEN);
    let o = store(&b, ".claude-o");
    let raw = "/w/x\x1b]0;owned\x07y\n\tz \x1b[31mred";
    told(
        &b,
        &mut st,
        vec![
            found_ago(&b, &o, "dirty", raw, "", 1),
            found_ago(&b, &o, "plain", "/w/p", "a\ttitle", 2),
        ],
    );
    let done = conversations(&b, &mut st, &[]);
    assert_eq!(
        done.text,
        "dirty  1m  xy z red · /w/xy z red · acct-o\n\
         plain  2m  a title · /w/p · acct-o"
    );
    assert!(!done.text.chars().any(|c| c.is_control() && c != '\n'));
    assert_eq!(done.data[0]["folder"], raw);
}
