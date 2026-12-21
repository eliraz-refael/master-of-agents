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
    FAKE_CODEX_FIRST_ID, FAKE_CODEX_LAUNCH, FakeStep, fake_claude, fake_codex, wait_for,
    write_codex_script,
};
use serde_json::{Value, json};

use common::*;

/// The sentences the user sees.
const NOT_STARTED: &str = "not started yet";
const TRUST_NEED: &str = "Codex is asking whether to trust this folder";

/// A root with a Claude and a Codex account (the Codex one opens sessions), and `moa` on a
/// terminal with the cockpit built.
fn codex_rig() -> Rig {
    let tb = moa_testkit::TempBrain::new(None);
    let root = tb.root().to_path_buf();
    let work = root.join("work");
    let (claude_store, codex_store) = (root.join(".claude-a"), root.join(".codex-c"));
    for dir in [&work, &claude_store, &codex_store] {
        fs::create_dir_all(dir).unwrap();
    }
    let toml = format!(
        "[brains.default]\nfolders = [\"{}\"]\nopen_account = \"acct-c\"\n\n\
         [accounts.acct-a]\nkind = \"claude\"\nstore = \"{}\"\nlauncher = \"{}\"\n\n\
         [accounts.acct-c]\nkind = \"codex\"\nstore = \"{}\"\nlauncher = \"{}\"\n",
        work.display(),
        claude_store.display(),
        fake_claude().display(),
        codex_store.display(),
        fake_codex().display()
    );
    let paths = tb.paths();
    fs::create_dir_all(paths.config_dir()).unwrap();
    fs::write(paths.config_file(), toml).unwrap();
    let term = cockpit_up(&tb);
    Rig { term, tb }
}

/// Writes the entry Codex writes in `<root>/.codex-c/config.toml` once the user trusts `dir`.
fn trust(r: &Rig, dir: &Path) {
    let file = r.tb.root().join(".codex-c/config.toml");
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

fn gate(n: u32) -> FakeStep {
    FakeStep::Wait {
        file: format!("gate{n}"),
    }
}

/// Opens gate `n` of the script in `dir`.
fn open_gate(dir: &Path, n: u32) {
    fs::write(dir.join(format!("gate{n}")), "").unwrap();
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
            gate(1),
            prompt("tidy the notes"),
            gate(2),
            tool("PermissionRequest", "Bash"),
            gate(3),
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

    open_gate(&dir, 1);
    let row = shows_state(&r, &s.id, "working", Some("tidy the notes"));
    assert_eq!(row["conversation"], FAKE_CODEX_FIRST_ID, "{row}");
    open_gate(&dir, 2);
    shows_state(&r, &s.id, "waiting", Some("permission: Bash"));
    open_gate(&dir, 3);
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
            gate(1),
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
    open_gate(&dir, 1);
    shows_state(&r, &s.id, "idle", Some("interrupted"));
    let n = wait_for(SHOWS, || {
        (events(&r.tb, &s.id, "turn.interrupted") == 1).then_some(())
    });
    assert!(n.is_some(), "{}", events(&r.tb, &s.id, "turn.interrupted"));
}
