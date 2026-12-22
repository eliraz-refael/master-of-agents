//! fake-codex records how it was launched and fires the hooks given as `-c hooks.<Event>=…`
//! the way Codex does, from a script.

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use moa_testkit::{
    FAKE_CODEX_FIRST_ID, FAKE_CODEX_LAUNCH, FAKE_CODEX_RUN, FAKE_CODEX_UNKNOWN, FakeStep, Owned,
    Terminal, ended_within, fake_codex, wait_for, write_codex_script,
};
use serde_json::{Value, json};

const TURN1: &str = "01b00000-0000-7000-8000-0000000000a1";
const TURN2: &str = "01b00000-0000-7000-8000-0000000000a2";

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

/// The `-c hooks.<event>=…` argument whose hook appends its stdin and a newline to
/// `<dir>/seen.jsonl`.
fn hook_arg(dir: &Path, event: &str) -> [String; 2] {
    let command = format!(
        "cat >> {0}/seen.jsonl; echo >> {0}/seen.jsonl",
        dir.display()
    );
    [
        "-c".into(),
        format!("hooks.{event}=[{{hooks=[{{type=\"command\",command={command:?},async=true}}]}}]"),
    ]
}

/// fake-codex in `dir`, with `-C <dir>`, the flags Codex gets, a hook on each of `events`
/// and `extra` after them.
fn spawn(dir: &Path, events: &[&str], extra: &[&str]) -> Owned {
    let mut cmd = Command::new(fake_codex());
    cmd.arg("-C").arg(dir).arg("--no-daemon");
    for event in events {
        cmd.args(hook_arg(dir, event));
    }
    cmd.args(extra)
        .current_dir(dir)
        .env("CODEX_HOME", dir.join("store"))
        .env("HOME", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map(Owned::from)
        .expect("start fake-codex")
}

/// Waits for `child` to exit on its own, for 10 seconds at most: the one bounded wait every
/// test goes through.
fn finish(child: Owned) -> Output {
    ended_within(child, Duration::from_secs(10))
}

/// `cmd` (a fake-codex) run to its end, with its stdout and stderr, in `dir`'s sandbox.
fn run_within(cmd: &mut Command, dir: &Path) -> Output {
    let child = cmd
        .current_dir(dir)
        .env("CODEX_HOME", dir.join("store"))
        .env("HOME", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start fake-codex");
    finish(Owned::from(child))
}

/// What the hooks saw, one payload per line.
fn seen(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("seen.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).expect("a payload"))
        .collect()
}

fn names(seen: &[Value]) -> Vec<&str> {
    seen.iter()
        .map(|p| p["hook_event_name"].as_str().unwrap())
        .collect()
}

#[test]
fn it_records_its_launch_and_fires_a_lazy_start() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[
            prompt("tidy the notes"),
            hook("Stop", json!({"last_assistant_message": "All tidy."})),
            FakeStep::Exit,
        ],
    );
    let child = spawn(
        dir.path(),
        &["SessionStart", "UserPromptSubmit", "Stop"],
        &[],
    );
    finish(child);

    let launch: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join(FAKE_CODEX_LAUNCH)).unwrap())
            .unwrap();
    let argv = launch["argv"].as_array().unwrap();
    assert_eq!(argv[0], "-C");
    assert_eq!(argv[2], "--no-daemon");
    assert_eq!(argv.len(), 3 + 6, "{argv:?}");
    assert_eq!(
        launch["codex_home"],
        dir.path().join("store").to_str().unwrap()
    );

    let seen = seen(dir.path());
    let cwd = dir.path().canonicalize().unwrap();
    assert_eq!(names(&seen), ["SessionStart", "UserPromptSubmit", "Stop"]);
    let transcript = dir
        .path()
        .join("store")
        .join("sessions/2026/01/01")
        .join(format!(
            "rollout-2026-01-01T09-00-00-{FAKE_CODEX_FIRST_ID}.jsonl"
        ));
    for payload in &seen {
        assert_eq!(payload["session_id"], FAKE_CODEX_FIRST_ID);
        // The process's cwd, which macOS reports with /tmp resolved.
        assert_eq!(payload["cwd"], cwd.to_str().unwrap());
        assert_eq!(payload["model"], "gpt-test");
        assert_eq!(payload["permission_mode"], "default");
        assert_eq!(payload["transcript_path"], transcript.to_str().unwrap());
    }
    assert_eq!(seen[0]["source"], "startup");
    assert!(seen[0].get("turn_id").is_none(), "{}", seen[0]);
    assert_eq!(seen[1]["prompt"], "tidy the notes");
    assert_eq!(seen[1]["turn_id"], TURN1);
    assert_eq!(seen[2]["last_assistant_message"], "All tidy.");
    assert_eq!(seen[2]["turn_id"], TURN1);
    assert!(!transcript.exists(), "the transcript is never written");
}

#[test]
fn a_second_prompt_mid_turn_is_a_steer() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[
            prompt("one"),
            prompt("two"),
            hook("Stop", json!({})),
            prompt("three"),
            FakeStep::Exit,
        ],
    );
    finish(spawn(
        dir.path(),
        &["SessionStart", "UserPromptSubmit", "Stop"],
        &[],
    ));
    let seen = seen(dir.path());
    assert_eq!(
        names(&seen),
        [
            "SessionStart",
            "UserPromptSubmit",
            "UserPromptSubmit",
            "Stop",
            "UserPromptSubmit"
        ]
    );
    let turns: Vec<&str> = seen[1..]
        .iter()
        .map(|p| p["turn_id"].as_str().unwrap())
        .collect();
    assert_eq!(turns, [TURN1, TURN1, TURN1, TURN2]);
}

#[test]
fn only_events_with_a_hook_fire() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[prompt("hello"), hook("Stop", json!({})), FakeStep::Exit],
    );
    finish(spawn(dir.path(), &["UserPromptSubmit"], &[]));
    // No SessionStart hook, so the lazy start writes nothing either.
    assert_eq!(names(&seen(dir.path())), ["UserPromptSubmit"]);
}

#[test]
fn a_launch_prompt_fires_start_then_prompt() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(dir.path(), &[hook("Stop", json!({})), FakeStep::Exit]);
    finish(spawn(
        dir.path(),
        &["SessionStart", "UserPromptSubmit", "Stop"],
        &["--", "check the import"],
    ));
    let seen = seen(dir.path());
    assert_eq!(names(&seen), ["SessionStart", "UserPromptSubmit", "Stop"]);
    assert_eq!(seen[1]["prompt"], "check the import");
    assert_eq!(seen[1]["turn_id"], TURN1);
    assert_eq!(seen[2]["turn_id"], TURN1);
}

#[test]
fn bad_flags_and_bad_hooks_exit_non_zero() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| run_within(Command::new(fake_codex()).args(args), dir.path());
    let out = run(&["--frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fake-codex: unknown flag"));
    let out = run(&["-c", "hooks.Stop=[{"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fake-codex: bad -c hooks.Stop"));
    // So is a hook flag with no value.
    let out = run(&["-c", "hooks.Stop"]);
    assert_eq!(out.status.code(), Some(3));
    // A hook with no command is as bad.
    let out = run(&["-c", "hooks.Stop=[{hooks=[{type=\"command\"}]}]"]);
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn with_no_script_it_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = spawn(dir.path(), &["SessionStart", "UserPromptSubmit"], &[]);
    // The launch record is the first thing it writes: once it is there, it has started.
    wait_for(Duration::from_secs(10), || {
        dir.path().join(FAKE_CODEX_LAUNCH).exists().then_some(())
    })
    .expect("fake-codex starts");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        child.try_wait().unwrap().is_none(),
        "it hangs, as idle Codex"
    );
    assert!(!dir.path().join("seen.jsonl").exists());
}

#[test]
fn a_step_it_doesnt_do_yet_panics_saying_so() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(dir.path(), &[FakeStep::Clear]);
    let out = run_within(&mut Command::new(fake_codex()), dir.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("fake-codex doesn't do Clear"));
}

#[test]
fn a_hook_past_its_timeout_is_killed_and_the_script_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(dir.path(), &[prompt("hello"), FakeStep::Exit]);
    let slow = format!("sleep 30; echo late >> {}/seen.jsonl", dir.path().display());
    let started = Instant::now();
    finish(spawn(
        dir.path(),
        &[],
        &[
            "-c",
            &format!(
                "hooks.UserPromptSubmit=[{{hooks=[{{type=\"command\",command={slow:?},timeout=1}}]}}]"
            ),
        ],
    ));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!dir.path().join("seen.jsonl").exists());
}

#[test]
fn an_explicit_turn_id_stays_out_of_the_count() {
    let dir = tempfile::tempdir().unwrap();
    let other = "01b00000-0000-7000-8000-0000000000ff";
    write_codex_script(
        dir.path(),
        &[
            hook("PreToolUse", json!({"turn_id": other})),
            prompt("one"),
            hook("PostToolUse", json!({"turn_id": other})),
            hook("Stop", json!({})),
            hook("Stop", json!({"turn_id": other})),
            prompt("two"),
            FakeStep::Exit,
        ],
    );
    finish(spawn(
        dir.path(),
        &[
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "Stop",
        ],
        &[],
    ));
    let seen = seen(dir.path());
    let turns: Vec<&str> = seen.iter().filter_map(|p| p["turn_id"].as_str()).collect();
    assert_eq!(turns, [other, TURN1, other, TURN1, other, TURN2]);
}

const RESUMED: &str = "01b00000-0000-7000-8000-0000000000c9";

/// `fake-codex resume <id>` in `dir` as moa starts it: no `-C`, a hook on each of `events`,
/// and `extra` last.
fn spawn_resume(dir: &Path, id: &str, events: &[&str], extra: &[&str]) -> Owned {
    let mut cmd = Command::new(fake_codex());
    cmd.args(["resume", id, "--no-daemon", "--no-alt-screen"]);
    for event in events {
        cmd.args(hook_arg(dir, event));
    }
    cmd.args(["-c", "tui.resume_cwd=\"session\""])
        .args(extra)
        .current_dir(dir)
        .env("CODEX_HOME", dir.join("store"))
        .env("HOME", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Owned::from)
        .expect("start fake-codex")
}

#[test]
fn a_resume_starts_on_the_given_id_with_source_resume() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(dir.path(), &[prompt("go on"), FakeStep::Exit]);
    finish(spawn_resume(
        dir.path(),
        RESUMED,
        &["SessionStart", "UserPromptSubmit"],
        &[],
    ));
    let seen = seen(dir.path());
    assert_eq!(names(&seen), ["SessionStart", "UserPromptSubmit"]);
    assert_eq!(seen[0]["source"], "resume");
    assert_eq!(seen[0]["session_id"], RESUMED);
    assert_eq!(seen[1]["session_id"], RESUMED);
    let launch: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join(FAKE_CODEX_LAUNCH)).unwrap())
            .unwrap();
    assert_eq!(launch["argv"][0], "resume");
    assert_eq!(launch["argv"][1], RESUMED);
}

#[test]
fn an_unknown_id_exits_1_and_fires_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(FAKE_CODEX_UNKNOWN),
        format!("other\n{RESUMED}\n"),
    )
    .unwrap();
    write_codex_script(dir.path(), &[prompt("go on"), FakeStep::Exit]);
    let out = run_within(
        Command::new(fake_codex())
            .args(["resume", RESUMED, "--no-daemon"])
            .args(hook_arg(dir.path(), "SessionStart")),
        dir.path(),
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains(&format!("ERROR: No saved session found with ID {RESUMED}."))
    );
    assert!(dir.path().join(FAKE_CODEX_LAUNCH).exists());
    assert!(seen(dir.path()).is_empty());
}

#[test]
fn resume_with_a_prompt_runs_the_prompt_in_that_conversation() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(dir.path(), &[FakeStep::Exit]);
    finish(spawn_resume(
        dir.path(),
        RESUMED,
        &["SessionStart", "UserPromptSubmit"],
        &["--", "carry on"],
    ));
    let seen = seen(dir.path());
    assert_eq!(names(&seen), ["SessionStart", "UserPromptSubmit"]);
    assert_eq!(seen[0]["source"], "resume");
    assert_eq!(seen[1]["prompt"], "carry on");
    assert_eq!(seen[1]["session_id"], RESUMED);
}

#[test]
fn another_subcommand_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["fork", "exec"] {
        let out = run_within(Command::new(fake_codex()).args([sub, RESUMED]), dir.path());
        assert_eq!(out.status.code(), Some(2), "{sub}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("fake-codex: unknown subcommand"));
    }
}

/// A reader never sees the launch record partly written: no file, or the whole line.
#[test]
fn the_launch_record_is_never_seen_partial() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FAKE_CODEX_UNKNOWN), format!("{RESUMED}\n")).unwrap();
    let record = dir.path().join(FAKE_CODEX_LAUNCH);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut seen = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(text) = fs::read_to_string(&record) {
                    let launch: Value = serde_json::from_str(&text)
                        .unwrap_or_else(|e| panic!("a partial record {text:?}: {e}"));
                    assert!(launch["argv"].is_array(), "{launch}");
                    seen += 1;
                }
            }
            seen
        });
        for _ in 0..100 {
            let out = run_within(
                Command::new(fake_codex()).args(["resume", RESUMED]),
                dir.path(),
            );
            assert_eq!(out.status.code(), Some(1));
            fs::remove_file(&record).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(reader.join().unwrap() > 0, "the reader saw no record");
    });
}

/// fake-codex on a pty, in `dir`, with a hook on each of `events`: what a Codex tab is.
fn spawn_on_a_pty(dir: &Path, events: &[&str]) -> Terminal {
    let mut args: Vec<std::ffi::OsString> = vec!["-C".into(), dir.into(), "--no-daemon".into()];
    for event in events {
        args.extend(hook_arg(dir, event).map(Into::into));
    }
    // The pty's environment starts empty, and a hook's `cat` is found through `PATH`.
    let env = [
        ("CODEX_HOME".into(), dir.join("store").into()),
        ("HOME".into(), dir.into()),
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
    ];
    let tab = Terminal::spawn(&fake_codex(), &args, &env, 80, 24).expect("start fake-codex");
    // Its prompt box is up once bracketed paste is on: a paste before it would be cooked.
    assert!(
        tab.wait_for_text("\x1b[?2004h", Duration::from_secs(10)),
        "{}",
        tab.tail(200)
    );
    tab
}

/// What a terminal sends for a paste of `text` and an Enter.
fn paste_and_enter(tab: &Terminal, text: &str) {
    tab.press(format!("\x1b[200~{text}\x1b[201~").as_bytes());
    tab.press(b"\r");
}

/// Waits until the hooks have seen `n` payloads.
fn seen_count(dir: &Path, n: usize) -> Vec<Value> {
    wait_for(Duration::from_secs(10), || {
        Some(seen(dir)).filter(|s| s.len() >= n)
    })
    .unwrap_or_else(|| panic!("fewer than {n} events: {:?}", seen(dir)))
}

#[test]
fn an_answer_fires_the_pasted_prompt_and_its_stop() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[
            prompt("tidy the notes"),
            hook("Stop", json!({"last_assistant_message": "All tidy."})),
            FakeStep::Answer {
                reply: "Renewed through May.".into(),
            },
            FakeStep::Hang,
        ],
    );
    let tab = spawn_on_a_pty(dir.path(), &["SessionStart", "UserPromptSubmit", "Stop"]);
    paste_and_enter(&tab, "Is the domain\nrenewed?");
    let seen = seen_count(dir.path(), 5);
    assert_eq!(
        names(&seen),
        [
            "SessionStart",
            "UserPromptSubmit",
            "Stop",
            "UserPromptSubmit",
            "Stop"
        ]
    );
    assert_eq!(seen[3]["prompt"], "Is the domain\nrenewed?");
    assert_eq!(seen[4]["last_assistant_message"], "Renewed through May.");
    assert_eq!(seen[3]["turn_id"], TURN2, "a new turn");
    assert_eq!(seen[4]["turn_id"], TURN2);
}

#[test]
fn an_answer_mid_turn_is_a_steer() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[
            prompt("tidy the notes"),
            FakeStep::Answer {
                reply: "Renewed through May.".into(),
            },
            FakeStep::Hang,
        ],
    );
    let tab = spawn_on_a_pty(dir.path(), &["SessionStart", "UserPromptSubmit", "Stop"]);
    paste_and_enter(&tab, "Is the domain renewed?");
    let seen = seen_count(dir.path(), 4);
    assert_eq!(
        names(&seen),
        [
            "SessionStart",
            "UserPromptSubmit",
            "UserPromptSubmit",
            "Stop"
        ]
    );
    assert_eq!(seen[2]["prompt"], "Is the domain renewed?");
    assert_eq!(seen[2]["turn_id"], TURN1, "the running turn's id");
    assert_eq!(seen[3]["turn_id"], TURN1);
}

#[test]
fn a_run_sees_the_conversation_id() {
    let dir = tempfile::tempdir().unwrap();
    write_codex_script(
        dir.path(),
        &[
            FakeStep::Run {
                argv: ["/bin/sh", "-c", "echo $CODEX_THREAD_ID"]
                    .map(String::from)
                    .to_vec(),
            },
            FakeStep::Exit,
        ],
    );
    finish(spawn(dir.path(), &[], &[]));
    let ran = fs::read_to_string(dir.path().join(FAKE_CODEX_RUN)).unwrap();
    let line: Value = serde_json::from_str(ran.lines().next().unwrap()).unwrap();
    assert_eq!(line["stdout"], format!("{FAKE_CODEX_FIRST_ID}\n"));
    assert_eq!(line["code"], 0);
}
