//! Codex sessions end to end: the real `moa` binaries, a TempBrain's own terminal server,
//! and `fake-codex` as the launcher of a Codex account. `moactl open` starts it in a tab with
//! the flags Codex gets, its scripted hooks take the real path (`moa hook codex` to the
//! daemon), and `moa ls` shows what the core made of them. Payloads are made up. A script's
//! gate is a file the test creates once it has seen what the steps before it did, so every
//! wait is for what moa shows, never a fixed time.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use moa_testkit::{
    FAKE_CODEX_FIRST_ID, FAKE_CODEX_LAUNCH, FAKE_CODEX_RUN, FAKE_CODEX_UNKNOWN, FakeStep,
    fake_claude_named_claude, fake_codex_named_codex, wait_for, write_codex_script,
};
use serde_json::{Value, json};

use common::*;

/// The sentences the user sees.
const NOT_STARTED: &str = "not started yet";
const TRUST_NEED: &str = "Codex is asking whether to trust this folder";
const RESUME_FAILED: &str = "Codex stopped before the conversation came back: it may have no \
    such conversation in acct-c's folder; start it fresh with moactl open";
const NO_CONVERSATION: &str =
    "moa can't tell which conversation that Codex runs; pass its id with --id";
/// A conversation id a hand-started Codex runs.
const CONV_X: &str = "01b00000-0000-7000-8000-0000000000a1";
const CONV_Y: &str = "01b00000-0000-7000-8000-0000000000a2";

/// A root with a Claude and a Codex account (the Codex one opens sessions), and `moa` on a
/// terminal with the cockpit built.
fn codex_rig() -> Rig {
    codex_rig_with(false)
}

/// [`codex_rig`], with a second Codex account `acct-d` (its own store) when `second`.
fn codex_rig_with(second: bool) -> Rig {
    // The rig's folders are all under /tmp, which the conversation index hides by default.
    let tb = moa_testkit::TempBrain::new(None);
    let root = tb.root().to_path_buf();
    let work = root.join("work");
    let (claude_store, codex_store) = (root.join(".claude-a"), root.join(".codex-c"));
    for dir in [&work, &claude_store, &codex_store] {
        fs::create_dir_all(dir).unwrap();
    }
    let toml = format!(
        "[brains.default]\nfolders = [\"{}\"]\nopen_account = \"acct-c\"\n\n\
         [conversations]\nhide = []\n\n\
         [accounts.acct-a]\nkind = \"claude\"\nstore = \"{}\"\nlauncher = \"{}\"\n\n\
         [accounts.acct-c]\nkind = \"codex\"\nstore = \"{}\"\nlauncher = \"{}\"\n",
        work.display(),
        claude_store.display(),
        fake_claude_named_claude(&root).display(),
        codex_store.display(),
        fake_codex_named_codex(&root).display()
    );
    let toml = if second {
        let store = root.join(".codex-d");
        fs::create_dir_all(&store).unwrap();
        format!(
            "{toml}\n[accounts.acct-d]\nkind = \"codex\"\nstore = \"{}\"\nlauncher = \"{}\"\n",
            store.display(),
            fake_codex_named_codex(&root).display()
        )
    } else {
        toml
    };
    let paths = tb.paths();
    fs::create_dir_all(paths.config_dir()).unwrap();
    fs::write(paths.config_file(), toml).unwrap();
    let term = cockpit_up(&tb);
    Rig { term, tb }
}

/// Writes the entry Codex writes in `<root>/.codex-c/config.toml` once the user trusts `dir`.
fn trust(r: &Rig, dir: &Path) {
    trust_in(r, ".codex-c", dir);
}

/// [`trust`], in the account store `<root>/<store>`.
fn trust_in(r: &Rig, store: &str, dir: &Path) {
    let file = r.tb.root().join(store).join("config.toml");
    let mut text = fs::read_to_string(&file).unwrap_or_default();
    text += &format!(
        "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
        moa_platform::canonical(dir).display()
    );
    fs::write(file, text).unwrap();
}

/// `<root>/work/<name>`, made, canonical.
fn folder(r: &Rig, name: &str) -> PathBuf {
    let dir = r.tb.root().join("work").join(name);
    fs::create_dir_all(&dir).unwrap();
    moa_platform::canonical(&dir)
}

/// A hook step: `event` with these fields.
fn hook(event: &str, fields: Value) -> FakeStep {
    let Value::Object(fields) = fields else {
        panic!("fields are an object")
    };
    FakeStep::Hook {
        event: event.into(),
        fields,
    }
}

fn prompt(text: &str) -> FakeStep {
    hook("UserPromptSubmit", json!({"prompt": text}))
}

fn tool(event: &str, name: &str) -> FakeStep {
    hook(event, json!({"tool_name": name}))
}

/// `moactl open --bg <dir> --account acct-c`, with `steps` as fake-codex's script there when
/// given; the session.
#[track_caller]
fn open_codex(r: &Rig, dir: &Path, title: &str, steps: Option<&[FakeStep]>) -> Opened {
    if let Some(steps) = steps {
        write_codex_script(dir, steps);
    }
    let path = dir.display().to_string();
    let args = [
        "--json",
        "open",
        "--bg",
        &path,
        "--account",
        "acct-c",
        "--title",
        title,
    ];
    let data: Value = serde_json::from_str(&moactl_ok(&r.tb, &r.term, &args)).unwrap();
    let id = data["id"].as_str().unwrap_or_else(|| panic!("{data}"));
    Opened {
        id: id.to_string(),
        dir: dir.to_path_buf(),
    }
}

/// Waits until session `id` shows `display` with `why`; its row.
#[track_caller]
fn shows_state(r: &Rig, id: &str, display: &str, why: Option<&str>) -> Value {
    let seen = wait_for(SHOWS, || {
        let row = ls_row(&r.tb, id)?;
        (row["display"] == display && row["why"].as_str() == why).then_some(row)
    });
    seen.unwrap_or_else(|| {
        panic!(
            "{id} never showed {display:?} ({why:?}): {:?}\n{}",
            ls_row(&r.tb, id),
            what_happened(&r.tb, &r.term)
        )
    })
}

/// What fake-codex recorded of its launch in `dir`, once it has.
#[track_caller]
fn launch_of(dir: &Path) -> Value {
    let file = dir.join(FAKE_CODEX_LAUNCH);
    let text = wait_for(SHOWS, || fs::read_to_string(&file).ok())
        .unwrap_or_else(|| panic!("fake-codex never started in {}", dir.display()));
    serde_json::from_str(&text).unwrap()
}

fn argv_of(launch: &Value) -> Vec<&str> {
    launch["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect()
}

/// A trusted folder opens: the tab is Codex's with the launch flags, nothing shows until its
/// first event ("not started yet"), and each turn, permission request and end shows as it is.
/// Closing the tab puts it to sleep.
#[test]
fn a_codex_session_opens_and_shows_its_true_state() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let s = open_codex(
        &r,
        &dir,
        "Lamp",
        Some(&[
            gate("gate1"),
            prompt("tidy the notes"),
            gate("gate2"),
            tool("PermissionRequest", "Bash"),
            gate("gate3"),
            tool("PostToolUse", "Bash"),
            hook("Stop", json!({"last_assistant_message": "All tidy."})),
            FakeStep::Hang,
        ]),
    );

    let row = shows_state(&r, &s.id, "idle", Some(NOT_STARTED));
    assert_eq!(row["conversation"], Value::Null, "{row}");
    assert_eq!(row["account"], "acct-c", "{row}");

    let launch = launch_of(&dir);
    let argv = argv_of(&launch);
    let at = argv.iter().position(|a| *a == "-C").expect("-C");
    assert_eq!(argv[at + 1], dir.display().to_string(), "{argv:?}");
    for flag in [
        "--no-daemon",
        "--no-alt-screen",
        "--dangerously-bypass-hook-trust",
        "check_for_update_on_startup=false",
    ] {
        assert!(argv.contains(&flag), "no {flag}: {argv:?}");
    }
    let hooks = argv.iter().filter(|a| a.starts_with("hooks.")).count();
    assert_eq!(hooks, 9, "{argv:?}");
    assert_eq!(
        launch["codex_home"],
        moa_platform::canonical(&r.tb.root().join(".codex-c"))
            .display()
            .to_string()
    );
    assert_eq!(launch["moa_session"], s.id.as_str());

    open_gate(&dir, "gate1");
    let row = shows_state(&r, &s.id, "working", Some("tidy the notes"));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
    open_gate(&dir, "gate2");
    shows_state(&r, &s.id, "waiting", Some("permission: Bash"));
    open_gate(&dir, "gate3");
    shows_state(&r, &s.id, "done", Some("All tidy."));

    // The agent in the tab ends with no SessionEnd: tmux says its pane exited, and the
    // session sleeps. (`kill-window` says nothing of it: tmux destroys the pane first.)
    let pane = session_pane(&r.tb, &r.term, &s.id);
    let pid = displayed(&r.tb, &["-t", &pane], "#{pane_pid}");
    let killed = std::process::Command::new("kill")
        .args(["-9", pid.trim()])
        .status()
        .unwrap();
    assert!(killed.success(), "kill {pid}");
    shows_state(&r, &s.id, "asleep", Some(""));
}

/// A folder Codex hasn't trusted shows the need, with a toast, until the entry is written.
#[test]
fn a_folder_codex_hasnt_trusted_needs_you_until_it_does() {
    let r = codex_rig();
    let dir = folder(&r, "kiln");
    let s = open_codex(&r, &dir, "Kiln", None);

    shows_state(&r, &s.id, "waiting", Some(TRUST_NEED));
    // A session's own tab isn't on the terminal's screen, so the need is a toast.
    r.on_screen(&["Kiln is waiting on you"], true);

    trust(&r, &dir);
    shows_state(&r, &s.id, "idle", Some(NOT_STARTED));
}

/// `moactl send new` on a task of a project opens a Codex session under the brain's account,
/// with the text as Codex's first prompt.
#[test]
fn send_new_starts_codex_with_the_text() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let path = dir.display().to_string();
    moactl_ok(&r.tb, &r.term, &["project", "lantern", "--add", &path]);
    let added = moactl_ok(
        &r.tb,
        &r.term,
        &["task", "add", "lantern", "Check the import"],
    );
    let task = added
        .trim()
        .strip_prefix("task #")
        .and_then(|t| t.strip_suffix(" added"))
        .unwrap_or_else(|| panic!("not an add reply: {added}"));
    moactl_ok(
        &r.tb,
        &r.term,
        &["send", "new", "check the import", "--task", task],
    );

    let launch = launch_of(&dir);
    let argv = argv_of(&launch);
    assert!(
        argv.ends_with(&["--", "check the import"]),
        "argv: {argv:?}"
    );
    let id = launch["moa_session"].as_str().unwrap();
    let row = shows_state(&r, id, "working", Some("check the import"));
    assert_eq!(row["account"], "acct-c", "{row}");
}

/// A question outlives its turn, and Esc ends a turn as idle, not as finished.
#[test]
fn a_question_outlives_its_turn_and_esc_is_idle() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let asked = hook(
        "PreToolUse",
        json!({
            "tool_name": "request_user_input_async",
            "tool_input": {"questions": [{"title": "Red or blue?", "options": ["Red", "Blue"]}]}
        }),
    );
    let s = open_codex(
        &r,
        &dir,
        "Lamp",
        Some(&[
            hook("UserPromptSubmit", json!({})),
            asked,
            tool("PostToolUse", "request_user_input_async"),
            hook(
                "Stop",
                json!({"last_assistant_message": "I sent the poll."}),
            ),
            gate("gate1"),
            prompt("red"),
            tool("PreToolUse", "Bash"),
            hook("Interrupt", json!({})),
            FakeStep::Hang,
        ]),
    );

    shows_state(&r, &s.id, "question", Some("Red or blue?"));
    // The user presses Esc in the tab, so they have looked at it: the first turn's end,
    // which they hadn't seen, is seen, and the Esc'd turn leaves the session idle, not done.
    let ended = wait_for(SHOWS, || {
        (events(&r.tb, &s.id, "turn.ended") == 1).then_some(())
    });
    assert!(ended.is_some(), "the first turn never ended");
    moactl_ok(&r.tb, &r.term, &["focus", &s.id]);
    open_gate(&dir, "gate1");
    shows_state(&r, &s.id, "idle", Some("interrupted"));
    let n = wait_for(SHOWS, || {
        (events(&r.tb, &s.id, "turn.interrupted") == 1).then_some(())
    });
    assert!(n.is_some(), "{}", events(&r.tb, &s.id, "turn.interrupted"));
}

/// A turn, its end, and then the script waits at gate 1: the first run of a session whose
/// conversation is [`FAKE_CODEX_FIRST_ID`], at rest ("done").
fn one_turn_then_gate() -> Vec<FakeStep> {
    vec![
        prompt("tidy the notes"),
        hook("Stop", json!({"last_assistant_message": "All tidy."})),
        gate("gate1"),
        FakeStep::Hang,
    ]
}

/// Opens a session in a trusted folder `name` with `steps`, and waits for its turn to end.
#[track_caller]
fn opened_and_done(r: &Rig, name: &str, steps: &[FakeStep]) -> Opened {
    let dir = folder(r, name);
    trust(r, &dir);
    let s = open_codex(r, &dir, "Lamp", Some(steps));
    let row = shows_state(r, &s.id, "done", Some("All tidy."));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
    s
}

/// `moactl sleep <id>`, then the session shows asleep.
#[track_caller]
fn sleep(r: &Rig, id: &str) {
    moactl_ok(&r.tb, &r.term, &["sleep", id]);
    shows_state(r, id, "asleep", Some(""));
}

/// What the next run of fake-codex in `dir` records: the old record is removed first.
fn forget_launch(dir: &Path) {
    let _ = fs::remove_file(dir.join(FAKE_CODEX_LAUNCH));
}

/// How many sessions `moactl ls` lists for conversation `conv`.
fn sessions_on(r: &Rig, conv: &str) -> usize {
    ls_rows(&r.tb)
        .iter()
        .filter(|row| row["conversation"] == conv)
        .count()
}

/// Sleep, resume: the tab's Codex is started on the conversation it had, its flags, and no
/// `-C`; it reads `not started yet` until its first event; and it is the same session.
#[test]
fn a_codex_session_sleeps_and_comes_back_on_its_conversation() {
    let r = codex_rig();
    let s = opened_and_done(&r, "lantern", &one_turn_then_gate());
    sleep(&r, &s.id);

    forget_launch(&s.dir);
    write_codex_script(
        &s.dir,
        &[gate("gate2"), prompt("and the shelves"), FakeStep::Hang],
    );
    let said = moactl_ok(&r.tb, &r.term, &["resume", &s.id]);
    assert!(said.starts_with("resumed "), "{said}");

    let launch = launch_of(&s.dir);
    let argv = argv_of(&launch);
    assert_eq!(&argv[..2], ["resume", FAKE_CODEX_FIRST_ID], "{argv:?}");
    assert!(!argv.contains(&"-C"), "{argv:?}");
    assert!(
        argv.windows(2)
            .any(|w| w == ["-c", "tui.resume_cwd=\"session\""]),
        "{argv:?}"
    );
    assert_eq!(launch["moa_session"], s.id.as_str());
    shows_state(&r, &s.id, "idle", Some(NOT_STARTED));

    open_gate(&s.dir, "gate2");
    let row = shows_state(&r, &s.id, "working", Some("and the shelves"));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
    assert_eq!(sessions_on(&r, FAKE_CODEX_FIRST_ID), 1);
}

/// `moactl send` to a sleeping session resumes it with the text as Codex's first prompt.
#[test]
fn a_send_to_a_sleeping_codex_session_resumes_it_with_the_text() {
    let r = codex_rig();
    let s = opened_and_done(&r, "lantern", &one_turn_then_gate());
    sleep(&r, &s.id);

    forget_launch(&s.dir);
    write_codex_script(&s.dir, &[FakeStep::Hang]);
    moactl_ok(&r.tb, &r.term, &["send", &s.id, "and the shelves"]);

    let launch = launch_of(&s.dir);
    let argv = argv_of(&launch);
    assert_eq!(&argv[..2], ["resume", FAKE_CODEX_FIRST_ID], "{argv:?}");
    assert!(argv.ends_with(&["--", "and the shelves"]), "{argv:?}");
    let row = shows_state(&r, &s.id, "working", Some("and the shelves"));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
}

/// A session that never had a prompt has no conversation: it resumes as a fresh start.
#[test]
fn a_codex_session_that_never_started_resumes_fresh() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let s = open_codex(
        &r,
        &dir,
        "Lamp",
        Some(&[gate("gate1"), prompt("first"), FakeStep::Hang]),
    );
    shows_state(&r, &s.id, "idle", Some(NOT_STARTED));
    launch_of(&dir);
    sleep(&r, &s.id);

    forget_launch(&dir);
    let said = moactl_ok(&r.tb, &r.term, &["resume", &s.id]);
    assert!(said.starts_with("resumed "), "{said}");
    let launch = launch_of(&dir);
    let argv = argv_of(&launch);
    assert!(!argv.contains(&"resume"), "{argv:?}");
    assert!(argv.contains(&"-C"), "{argv:?}");
    assert_eq!(launch["moa_session"], s.id.as_str());
    shows_state(&r, &s.id, "idle", Some(NOT_STARTED));
    open_gate(&dir, "gate1");
    shows_state(&r, &s.id, "working", Some("first"));
}

/// Codex has no such conversation: its error ends the tab, the session stays asleep, and
/// moa says what happened.
#[test]
fn a_resume_codex_cant_serve_says_so() {
    let r = codex_rig();
    let s = opened_and_done(&r, "lantern", &one_turn_then_gate());
    sleep(&r, &s.id);

    fs::write(
        s.dir.join(FAKE_CODEX_UNKNOWN),
        format!("{FAKE_CODEX_FIRST_ID}\n"),
    )
    .unwrap();
    forget_launch(&s.dir);
    moactl_ok(&r.tb, &r.term, &["resume", &s.id]);
    launch_of(&s.dir);

    let said = wait_for(SHOWS, || {
        activity(&r.tb).contains(RESUME_FAILED).then_some(())
    });
    assert!(said.is_some(), "{}", activity(&r.tb));
    shows_state(&r, &s.id, "asleep", Some(""));
}

/// The daemon stops and starts with the tab running: the session is still live and bound to
/// it, and the script's next event shows.
fn restarted_daemon_keeps(r: &Rig, s: &Opened, before: (&str, Option<&str>), after: (&str, &str)) {
    shows_state(r, &s.id, before.0, before.1);
    let pane = session_pane(&r.tb, &r.term, &s.id);
    shutdown(&r.tb);
    // Any request starts the daemon again.
    moactl_ok(&r.tb, &r.term, &["ls"]);
    shows_state(r, &s.id, before.0, before.1);
    assert_eq!(session_pane(&r.tb, &r.term, &s.id), pane);
    let row = ls_row(&r.tb, &s.id).unwrap();
    assert_eq!(row["tracked"], true, "{row}");

    open_gate(&s.dir, "gate1");
    shows_state(r, &s.id, after.0, Some(after.1));
}

#[test]
fn a_codex_tab_stays_bound_when_moas_daemon_restarts() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let mut steps = one_turn_then_gate();
    steps.pop();
    steps.extend([prompt("and the shelves"), FakeStep::Hang]);
    let s = open_codex(&r, &dir, "Lamp", Some(&steps));
    shows_state(&r, &s.id, "done", Some("All tidy."));
    restarted_daemon_keeps(
        &r,
        &s,
        ("done", Some("All tidy.")),
        ("working", "and the shelves"),
    );
    assert_eq!(
        ls_row(&r.tb, &s.id).unwrap()["conversation"],
        FAKE_CODEX_FIRST_ID
    );
}

#[test]
fn a_codex_not_started_yet_stays_bound_when_moas_daemon_restarts() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let s = open_codex(
        &r,
        &dir,
        "Lamp",
        Some(&[gate("gate1"), prompt("first"), FakeStep::Hang]),
    );
    launch_of(&dir);
    restarted_daemon_keeps(&r, &s, ("idle", Some(NOT_STARTED)), ("working", "first"));
}

/// Types `line` in a new terminal tab of `dir` as a user starts a Codex by hand: no moa
/// environment (the server's may carry one), `CODEX_HOME` acct-c's folder, and the line's
/// arguments after the `codex` link. The tab, once its Codex has started.
#[track_caller]
fn codex_by_hand(r: &Rig, dir: &Path, args: &str) -> String {
    let line = format!(
        "env -u MOA_SESSION -u MOA_BRAIN CODEX_HOME='{}' '{}' {args}",
        r.tb.root().join(".codex-c").display(),
        r.tb.root().join("bin/codex").display()
    );
    forget_launch(dir);
    let pane = type_in_new_tab(&r.tb, dir, &line);
    // Its own launch record: it had no moa environment, so no session.
    let launch = launch_of(dir);
    assert!(launch["moa_session"].is_null(), "{launch}");
    pane
}

/// Every pane of the server.
fn listed_panes(r: &Rig) -> Vec<String> {
    listed(&r.tb, &["list-panes", "-a"], "#{pane_id}")
}

/// A Codex typed into a tab is listed, adopted on its conversation, and restarted under moa
/// on it; one with no conversation on its command line is refused until it is given one.
#[test]
fn a_codex_started_by_hand_is_adopted_and_restarted_under_moa() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    let pane = codex_by_hand(&r, &dir, &format!("resume {CONV_X}"));

    let want = format!("UNTRACKED tab {pane}: acct-c in ");
    let listed = wait_for(SHOWS, || {
        let text = moactl_ok(&r.tb, &r.term, &["ls"]);
        text.lines().any(|l| l.starts_with(&want)).then_some(())
    });
    assert!(listed.is_some(), "{}", tab_shows(&r.tb, &pane));
    let said = moactl_ok(&r.tb, &r.term, &["adopt", &pane]);
    assert!(
        said.starts_with(&format!("adopted {CONV_X} (acct-c) in ")),
        "{said}"
    );

    // A second one, started with no conversation: refused, then given its id.
    let other = folder(&r, "kiln");
    let bare = codex_by_hand(&r, &other, "");
    let o = moactl_run(&r.tb, &["adopt", &bare]);
    assert!(!o.status.success(), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains(NO_CONVERSATION), "{}{}", out(&o), err(&o));
    let said = moactl_ok(&r.tb, &r.term, &["adopt", &bare, "--id", CONV_Y]);
    assert!(
        said.starts_with(&format!("adopted {CONV_Y} (acct-c) in ")),
        "{said}"
    );

    let rows = ls_rows(&r.tb);
    let id = rows
        .iter()
        .find(|row| row["conversation"] == CONV_X)
        .unwrap_or_else(|| panic!("{rows:?}"))["id"]
        .as_str()
        .unwrap()
        .to_string();

    trust(&r, &dir);
    forget_launch(&dir);
    let said = moactl_ok(&r.tb, &r.term, &["restart", &id]);
    assert!(said.starts_with("restarted "), "{said}");
    let launch = launch_of(&dir);
    let argv = argv_of(&launch);
    assert_eq!(&argv[..2], ["resume", CONV_X], "{argv:?}");
    assert!(launch["moa_session"].is_string(), "{launch}");
    let gone = wait_for(SHOWS, || {
        let panes = listed_panes(&r);
        (!panes.contains(&pane)).then_some(())
    });
    assert!(gone.is_some(), "the hand-started tab {pane} is still there");
    let row = ls_row(&r.tb, &id).unwrap();
    assert_eq!(row["conversation"], CONV_X, "{row}");
}

/// A tab closed with `tmux kill-window` (tmux reports no pane exit for it) puts its session to
/// sleep, for Codex and for Claude.
#[test]
fn a_codex_tab_killed_with_tmux_goes_to_sleep() {
    let r = codex_rig();
    let codex = opened_and_done(&r, "lantern", &one_turn_then_gate());

    let claude = open_claude(&r, "kiln", "Kiln", &[FakeStep::Hang]).id;
    shows_state(&r, &claude, "idle", Some(""));

    for id in [&codex.id, &claude] {
        let pane = session_pane(&r.tb, &r.term, id);
        tmux(&r.tb, &["kill-window", "-t", &pane]);
        shows_state(&r, id, "asleep", Some(""));
    }
}

/// What a Codex agent says back to an ask or a send, and what the Claude one does.
const CODEX_SAYS: &str = "The notes are in ~/work/lantern.";
const KITE_SAYS: &str = "Kite's build is green.";
const QUESTION: &str = "Where did you put the notes?";

/// `moactl open --bg <root>/work/<name> --account acct-a --title <title>`, its Claude playing
/// `steps` after its start; once moa has that start.
#[track_caller]
fn open_claude(r: &Rig, name: &str, title: &str, steps: &[FakeStep]) -> Opened {
    let mut all = vec![start_hook()];
    all.extend_from_slice(steps);
    let opened = open_session_account(&r.tb, &r.term, name, title, None, Some("acct-a"), &all);
    started(&r.tb, &r.term, &opened, title);
    opened
}

/// A trusted Codex session "Lamp" whose first turn is `prompt` and its end, then `steps`;
/// once that turn has ended.
#[track_caller]
fn codex_after_a_turn(r: &Rig, steps: &[FakeStep]) -> Opened {
    let mut all = vec![
        prompt("tidy the notes"),
        hook("Stop", json!({"last_assistant_message": "All tidy."})),
    ];
    all.extend_from_slice(steps);
    opened_and_done(r, "lantern", &all)
}

fn answer(reply: &str) -> FakeStep {
    FakeStep::Answer {
        reply: reply.into(),
    }
}

/// Waits until ask `id` has `status`; its reply.
#[track_caller]
fn ask_becomes(r: &Rig, id: u32, status: &str) -> String {
    let query = format!("SELECT status, coalesce(reply, '') FROM asks WHERE id = {id}");
    let want = format!("{status}\t");
    let seen = wait_for(SHOWS, || {
        let rows = sql(&r.tb, &query);
        let row = rows.first()?;
        row.strip_prefix(&want).map(str::to_string)
    });
    seen.unwrap_or_else(|| {
        panic!(
            "ask {id} never became {status}: {:?}\n{}",
            sql(&r.tb, &query),
            what_happened(&r.tb, &r.term)
        )
    })
}

/// A Claude session asks a Codex one that has ended a turn: its tab gets the framed ask, the
/// reply comes back to the Claude run, and `moactl asks` shows the ask answered.
#[test]
fn a_claude_session_asks_a_codex_one_and_hears_back() {
    let r = codex_rig();
    let lamp = codex_after_a_turn(&r, &[answer(CODEX_SAYS), FakeStep::Hang]);
    let kite = open_claude(
        &r,
        "kite",
        "Kite",
        &[
            gate("ask"),
            moactl_step(&r.tb, &["ask", "Lamp", QUESTION, "--timeout", "30"]),
            moactl_step(&r.tb, &["asks"]),
        ],
    );
    open_gate(&kite.dir, "ask");

    let asked = ran(&kite.dir, CLAUDE_RUN_RECORD, 0);
    assert_eq!(asked["code"], 0, "{asked}");
    assert_eq!(asked["stdout"], format!("{CODEX_SAYS}\n"), "{asked}");
    let listed = ran(&kite.dir, CLAUDE_RUN_RECORD, 1);
    let text = listed["stdout"].as_str().unwrap_or_default();
    assert!(text.contains("#1  Kite → Lamp  answered"), "{listed}");
    assert_eq!(ask_becomes(&r, 1, "answered"), CODEX_SAYS);
    let prompts = sql(
        &r.tb,
        &format!(
            "SELECT replace(last_prompt, char(10), '⏎') FROM sessions WHERE id = '{}'",
            lamp.id
        ),
    );
    assert_eq!(
        prompts,
        [format!(
            "[moa · message from Kite · ask #1] {QUESTION}⏎⏎\
             (Your reply this turn goes back to Kite as the answer.)"
        )]
    );
}

/// A Codex session asks a Claude one: its run file holds the reply, and the ask's row names
/// the Codex session as the asker.
#[test]
fn a_codex_session_asks_a_claude_one_and_hears_back() {
    let r = codex_rig();
    let kite = open_claude(&r, "kite", "Kite", &[answer(KITE_SAYS)]);
    let lamp = codex_after_a_turn(
        &r,
        &[
            gate("gate1"),
            moactl_step(
                &r.tb,
                &["ask", "Kite", "Is the build green?", "--timeout", "30"],
            ),
            moactl_step(&r.tb, &["asks"]),
            FakeStep::Hang,
        ],
    );
    open_gate(&lamp.dir, "gate1");

    let asked = ran(&lamp.dir, FAKE_CODEX_RUN, 0);
    assert_eq!(asked["code"], 0, "{asked}");
    assert_eq!(asked["stdout"], format!("{KITE_SAYS}\n"), "{asked}");
    let listed = ran(&lamp.dir, FAKE_CODEX_RUN, 1);
    let text = listed["stdout"].as_str().unwrap_or_default();
    assert!(text.contains("#1  Lamp → Kite  answered"), "{listed}");
    assert_eq!(
        sql(
            &r.tb,
            "SELECT from_session, from_name, to_session, status FROM asks"
        ),
        [format!("{}\tLamp\t{}\tanswered", lamp.id, kite.id)]
    );
}

/// A Codex tab that has ended no turn gets nothing pasted: the ask stays pending, the tab
/// shows no ask, until a turn ends; then it is answered.
#[test]
fn an_ask_waits_until_the_codex_tab_ends_a_turn() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    let lamp = open_codex(
        &r,
        &dir,
        "Lamp",
        Some(&[
            gate("gate1"),
            prompt("get going"),
            hook("Stop", json!({"last_assistant_message": "Going."})),
            answer(CODEX_SAYS),
            FakeStep::Hang,
        ]),
    );
    shows_state(&r, &lamp.id, "idle", Some(NOT_STARTED));
    let kite = open_claude(
        &r,
        "kite",
        "Kite",
        &[
            gate("ask"),
            moactl_step(&r.tb, &["ask", "Lamp", QUESTION, "--timeout", "30"]),
        ],
    );
    let moss = open_claude(
        &r,
        "moss",
        "Moss",
        &[gate("list"), moactl_step(&r.tb, &["asks"])],
    );
    open_gate(&kite.dir, "ask");

    // The ask is saved. Another session's `asks` is a round trip through the daemon after
    // that save; once it has come back, the ask is still unclaimed.
    assert_eq!(ask_becomes(&r, 1, "pending"), "");
    open_gate(&moss.dir, "list");
    let listed = ran(&moss.dir, CLAUDE_RUN_RECORD, 0);
    assert_eq!(listed["code"], 0, "{listed}");
    assert_eq!(
        sql(
            &r.tb,
            "SELECT status, claimed_at IS NULL FROM asks WHERE id = 1"
        ),
        ["pending\t1"],
        "{listed}"
    );
    let pane = session_pane(&r.tb, &r.term, &lamp.id);
    let tab = tab_shows(&r.tb, &pane);
    assert!(!tab.contains("[moa · message from"), "{tab}");
    assert_eq!(events(&r.tb, &lamp.id, "turn.started"), 0);
    shows_state(&r, &lamp.id, "idle", Some(NOT_STARTED));

    open_gate(&dir, "gate1");
    assert_eq!(ask_becomes(&r, 1, "answered"), CODEX_SAYS);
    let asked = ran(&kite.dir, CLAUDE_RUN_RECORD, 0);
    assert_eq!(asked["stdout"], format!("{CODEX_SAYS}\n"), "{asked}");
    // It was typed to the tab when the turn had ended, not before: an eager paste would have
    // claimed the ask before the first `turn.ended` the session saved.
    let times = sql(
        &r.tb,
        &format!(
            "SELECT a.claimed_at >= min(e.at), count(e.id) > 0 FROM asks a, events e \
             WHERE a.id = 1 AND e.session_id = '{}' AND e.kind = 'turn.ended'",
            lamp.id
        ),
    );
    assert_eq!(times, ["1\t1"], "{times:?}");
}

/// `moactl send` to a Codex session that has ended a turn: its prompt gets the text, and the
/// session shows the turn that answered it.
#[test]
fn a_send_reaches_a_codex_session() {
    let r = codex_rig();
    let lamp = codex_after_a_turn(&r, &[answer(CODEX_SAYS), FakeStep::Hang]);
    moactl_ok(&r.tb, &r.term, &["send", &lamp.id, "also tidy the shelves"]);

    let row = shows_state(&r, &lamp.id, "done", Some(CODEX_SAYS));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
    let prompts = sql(
        &r.tb,
        &format!("SELECT last_prompt FROM sessions WHERE id = '{}'", lamp.id),
    );
    assert!(
        prompts.iter().all(|p| p.contains("also tidy the shelves")),
        "{prompts:?}"
    );
    assert_eq!(prompts.len(), 1, "{prompts:?}");
}

/// A Codex agent moa launched is given the Codex note at its start, and its account's folder
/// holds moa's rules file.
#[test]
fn a_codex_agent_gets_the_note_and_the_rules_file() {
    let r = codex_rig();
    let lamp = codex_after_a_turn(&r, &[FakeStep::Hang]);

    let file = lamp.dir.join(".fake-codex.context");
    let context = wait_for(SHOWS, || {
        fs::read_to_string(&file).ok().filter(|t| t.ends_with('\n'))
    })
    .expect("the start's output");
    let said: Value = serde_json::from_str(context.trim_end()).unwrap();
    assert_eq!(
        said["hookSpecificOutput"],
        json!({
            "hookEventName": "SessionStart",
            "additionalContext": moa_core::peers::CODEX_PEERS_NOTE,
        })
    );
    let store = moa_platform::canonical(&r.tb.root().join(".codex-c"));
    let rules = fs::read_to_string(moa_core::codex::rules_file(&store)).expect("the rules file");
    assert_eq!(rules, moa_core::codex::MOA_RULES);
}

/// An id no session or conversation of moa's has.
const CONV_NEW: &str = "01b00000-0000-7000-8000-0000000000c1";

/// The ids of every session `moactl ls` lists.
fn session_ids(r: &Rig) -> Vec<String> {
    ls_rows(&r.tb)
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect()
}

/// Waits for exactly one session not in `before`; its row.
#[track_caller]
fn the_new_session(r: &Rig, before: &[String]) -> Value {
    let seen = wait_for(SHOWS, || {
        let fresh: Vec<Value> = ls_rows(&r.tb)
            .into_iter()
            .filter(|row| !before.contains(&row["id"].as_str().unwrap().to_string()))
            .collect();
        (!fresh.is_empty()).then_some(fresh)
    });
    let fresh = seen.unwrap_or_else(|| panic!("no new session\n{}", what_happened(&r.tb, &r.term)));
    assert_eq!(fresh.len(), 1, "{fresh:?}");
    fresh[0].clone()
}

/// An empty rollout file for conversation `conv`, named as Codex names it, in account store
/// `<root>/<store>`: moa reads its name only.
fn rollout_in(r: &Rig, store: &str, conv: &str) {
    let dir = r.tb.root().join(store).join("sessions/2026/12/22");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("rollout-2026-12-22T10-00-00-{conv}.jsonl")),
        "",
    )
    .unwrap();
}

/// `moactl conversations` lists a conversation moa saw, and its first 8 characters bring its
/// session back.
#[test]
fn conversations_lists_a_codex_conversation() {
    let r = codex_rig();
    let s = opened_and_done(&r, "lantern", &one_turn_then_gate());

    let listed = moactl_ok(&r.tb, &r.term, &["conversations"]);
    let line = listed
        .lines()
        .find(|l| l.contains(&FAKE_CODEX_FIRST_ID[..8]))
        .unwrap_or_else(|| panic!("no line for the conversation:\n{listed}"));
    for want in ["Lamp", "lantern", "acct-c", "session "] {
        assert!(line.contains(want), "{want:?} missing from {line:?}");
    }

    sleep(&r, &s.id);
    forget_launch(&s.dir);
    write_codex_script(&s.dir, &[FakeStep::Hang]);
    let said = moactl_ok(&r.tb, &r.term, &["resume", &FAKE_CODEX_FIRST_ID[..8]]);
    assert!(said.starts_with("resumed "), "{said}");
    let launch = launch_of(&s.dir);
    assert_eq!(&argv_of(&launch)[..2], ["resume", FAKE_CODEX_FIRST_ID]);
    assert_eq!(launch["moa_session"], s.id.as_str());
    assert_eq!(sessions_on(&r, FAKE_CODEX_FIRST_ID), 1);
}

/// A conversation moa never saw, whose rollout is in the second account's folder: a session
/// is made on that account, in the folder `moactl resume` ran in, and plays it.
#[test]
fn resume_brings_back_a_conversation_moa_never_saw() {
    let r = codex_rig_with(true);
    let dir = folder(&r, "lantern");
    trust_in(&r, ".codex-d", &dir);
    rollout_in(&r, ".codex-d", CONV_NEW);
    write_codex_script(
        &dir,
        &[
            gate("gate1"),
            prompt("and the shelves"),
            hook("Stop", json!({"last_assistant_message": "Shelved."})),
            FakeStep::Hang,
        ],
    );
    let before = session_ids(&r);

    // In the background: a tab on the screen is seen, and its finished turn shows idle, not
    // done, from the next focus change on.
    moactl_ok_in(&r.tb, &r.term, &dir, &["resume", CONV_NEW, "--bg"]);
    let session = the_new_session(&r, &before);
    let id = session["id"].as_str().unwrap();
    assert_eq!(session["account"], "acct-d", "{session}");
    assert_eq!(session["conversation"], CONV_NEW, "{session}");
    assert_eq!(session_ids(&r).len(), before.len() + 1);
    let folders = sql(
        &r.tb,
        &format!("select cwd || '|' || start_cwd from sessions where id = '{id}'"),
    );
    let here = dir.display().to_string();
    assert_eq!(folders, [format!("{here}|{here}")]);
    let feed = activity(&r.tb);
    assert!(
        feed.contains("imported lantern from acct-d's conversations"),
        "{feed}"
    );

    let launch = launch_of(&dir);
    assert_eq!(&argv_of(&launch)[..2], ["resume", CONV_NEW], "{launch}");
    shows_state(&r, id, "idle", Some(NOT_STARTED));
    open_gate(&dir, "gate1");
    shows_state(&r, id, "done", Some("Shelved."));
}

/// No account's folder holds the conversation and there are two Codex accounts: refused,
/// nothing made; named with `--account`, it comes back there.
#[test]
fn resume_with_an_account_when_no_folder_holds_it() {
    let r = codex_rig_with(true);
    let dir = folder(&r, "lantern");
    trust_in(&r, ".codex-d", &dir);
    write_codex_script(&dir, &[FakeStep::Hang]);
    let before = session_ids(&r);

    let o = moactl_run_in(&r.tb, &dir, &["resume", CONV_NEW]);
    assert!(!o.status.success(), "{}{}", out(&o), err(&o));
    let said = format!("{}{}", out(&o), err(&o));
    assert!(
        said.contains("no Codex account's folder holds that conversation; name one with --account"),
        "{said}"
    );
    assert_eq!(session_ids(&r), before);

    moactl_ok_in(
        &r.tb,
        &r.term,
        &dir,
        &["resume", CONV_NEW, "--account", "acct-d"],
    );
    let session = the_new_session(&r, &before);
    assert_eq!(session["account"], "acct-d", "{session}");
    assert_eq!(session["conversation"], CONV_NEW, "{session}");
    assert_eq!(&argv_of(&launch_of(&dir))[..2], ["resume", CONV_NEW]);
}

/// Codex has no such conversation (its error ends the tab): the session moa made for the id
/// is asleep and marked, the feed says so, and a second resume of the id makes no second
/// session.
#[test]
fn an_id_codex_doesnt_have_is_marked_failed() {
    let r = codex_rig();
    let dir = folder(&r, "lantern");
    trust(&r, &dir);
    fs::write(dir.join(FAKE_CODEX_UNKNOWN), format!("{CONV_NEW}\n")).unwrap();
    let before = session_ids(&r);

    moactl_ok_in(&r.tb, &r.term, &dir, &["resume", CONV_NEW]);
    let session = the_new_session(&r, &before);
    let id = session["id"].as_str().unwrap();
    launch_of(&dir);

    let said = wait_for(SHOWS, || {
        activity(&r.tb)
            .contains("Codex stopped before the conversation came back:")
            .then_some(())
    });
    assert!(said.is_some(), "{}", activity(&r.tb));
    shows_state(&r, id, "asleep", Some(""));
    assert_eq!(
        sql(
            &r.tb,
            &format!("select resume_failed from sessions where id = '{id}'")
        ),
        ["1"]
    );
    assert!(
        !listed(&r.tb, &["list-panes", "-a"], "#{@moa_session}").contains(&id.to_string()),
        "the session still has a tab"
    );

    // The same id again finds that session, and makes no other.
    let after = session_ids(&r);
    forget_launch(&dir);
    moactl_run_in(&r.tb, &dir, &["resume", CONV_NEW]);
    assert_eq!(session_ids(&r), after);
}
