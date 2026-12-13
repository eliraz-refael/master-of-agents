//! fake-claude runs an injected plugin's hooks the way Claude Code does, from a script.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use moa_agents::claude::project_slot;
use moa_testkit::{FakeStep, fake_claude, wait_for, write_script};
use serde_json::{Map, Value, json};

const ID1: &str = "00000000-0000-4000-8000-000000000001";
const ID2: &str = "00000000-0000-4000-8000-000000000002";

/// One hooks.json entry: the event, its optional matcher, the recorder's tag, and whether it is
/// async.
type Spec = (&'static str, Option<&'static str>, &'static str, bool);

struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    /// A plugin whose hooks all run a recorder. The recorder appends `$1` and its stdin to
    /// `$CALLS`; the entry tagged `start` also answers with a peers note on stdout.
    fn new(specs: &[Spec]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let recorder = dir.path().join("recorder.sh");
        fs::write(
            &recorder,
            "#!/bin/sh\nprintf '%s ' \"$1\" >> \"$CALLS\"\ncat >> \"$CALLS\"\necho >> \"$CALLS\"\n\
             if [ \"$1\" = start ]; then echo 'peers note'; fi\n",
        )
        .unwrap();
        fs::set_permissions(&recorder, fs::Permissions::from_mode(0o755)).unwrap();
        let mut events = Map::new();
        for (event, matcher, tag, is_async) in specs {
            let mut hook = json!({"type": "command", "command": recorder, "args": [tag]});
            if *is_async {
                hook["async"] = json!(true);
            }
            let mut entry = json!({ "hooks": [hook] });
            if let Some(m) = matcher {
                entry["matcher"] = json!(m);
            }
            events
                .entry(*event)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(entry);
        }
        let plugin = dir.path().join("plugin");
        fs::create_dir_all(plugin.join("hooks")).unwrap();
        fs::write(
            plugin.join("hooks/hooks.json"),
            json!({ "hooks": events }).to_string(),
        )
        .unwrap();
        Rig { dir }
    }

    fn work(&self) -> PathBuf {
        let work = self.dir.path().join("work");
        fs::create_dir_all(&work).unwrap();
        work
    }

    /// The plugin [`Rig::new`] wrote.
    fn plugin(&self) -> PathBuf {
        self.dir.path().join("plugin")
    }

    /// fake-claude with the plugin, as moa starts Claude: `--plugin-dir <plugin>`, then `args`.
    fn command(&self, steps: &[FakeStep], args: &[&str]) -> Command {
        let mut cmd = self.bare(steps);
        cmd.arg("--plugin-dir").arg(self.plugin()).args(args);
        cmd
    }

    /// fake-claude with no plugin and no arguments yet; `CLAUDE_CODE_PLUGIN_DIRS` unset.
    fn bare(&self, steps: &[FakeStep]) -> Command {
        let work = self.work();
        write_script(&work, steps);
        let mut cmd = Command::new(fake_claude());
        cmd.current_dir(&work)
            .env_remove("FAKE_CLAUDE_SCRIPT")
            .env_remove("CLAUDE_CODE_PLUGIN_DIRS")
            .env("CLAUDE_CONFIG_DIR", self.dir.path().join("config"))
            .env("CALLS", self.dir.path().join("calls"));
        cmd
    }

    /// A second plugin, `other`, whose `SessionStart` runs the recorder tagged `other`; and
    /// an account `settings.json` whose `env` points `CLAUDE_CODE_PLUGIN_DIRS` at it, as an
    /// account that loads a plugin of its own that way does.
    fn other_plugin_in_settings(&self) -> PathBuf {
        let other = self.dir.path().join("other");
        fs::create_dir_all(other.join("hooks")).unwrap();
        let recorder = self.dir.path().join("recorder.sh");
        let hook = json!({"type": "command", "command": recorder, "args": ["other"]});
        let hooks = json!({"hooks": {"SessionStart": [{"hooks": [hook]}]}});
        fs::write(other.join("hooks/hooks.json"), hooks.to_string()).unwrap();
        let store = self.dir.path().join("config");
        fs::create_dir_all(&store).unwrap();
        let settings = json!({"env": {"CLAUDE_CODE_PLUGIN_DIRS": other}});
        fs::write(store.join("settings.json"), settings.to_string()).unwrap();
        other
    }

    fn run(&self, steps: &[FakeStep], args: &[&str]) -> Output {
        self.command(steps, args).output().unwrap()
    }

    /// Where fake-claude keeps the transcript of `id`: `<store>/projects/<slot>/<id>.jsonl`.
    fn transcript(&self, id: &str) -> PathBuf {
        let slot = project_slot(&self.work().canonicalize().unwrap());
        self.dir
            .path()
            .join("config/projects")
            .join(slot)
            .join(format!("{id}.jsonl"))
    }

    /// The recorded calls as (tag, payload).
    fn calls(&self) -> Vec<(String, Value)> {
        fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let (tag, json) = l.split_once(' ').unwrap();
                (tag.to_string(), serde_json::from_str(json).unwrap())
            })
            .collect()
    }
}

fn hook(event: &str, fields: Value) -> FakeStep {
    FakeStep::Hook {
        event: event.into(),
        fields: fields.as_object().unwrap().clone(),
    }
}

fn tags(calls: &[(String, Value)]) -> Vec<&str> {
    calls.iter().map(|(t, _)| t.as_str()).collect()
}

#[test]
fn runs_matching_hooks_in_order_with_the_payload() {
    let rig = Rig::new(&[
        ("SessionStart", None, "start", false),
        ("Stop", None, "one", true),
        ("Stop", None, "two", true),
    ]);
    let id = "11111111-1111-4111-8111-111111111111";
    let out = rig.run(
        &[
            hook("SessionStart", json!({"source": "startup"})),
            hook("Stop", json!({"last_assistant_message": "Lantern is lit"})),
            FakeStep::Exit,
        ],
        &["--session-id", id, "--name", "t"],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["start", "one", "two"]);
    let start = &calls[0].1;
    assert_eq!(start["hook_event_name"], "SessionStart");
    assert_eq!(start["session_id"], id);
    assert_eq!(start["source"], "startup");
    assert_eq!(
        start["cwd"],
        rig.work().canonicalize().unwrap().to_str().unwrap()
    );
    // R34: the transcript is in the store, under the cwd's project slot, from the start.
    assert_eq!(
        start["transcript_path"].as_str().unwrap(),
        rig.transcript(id).to_str().unwrap()
    );
    assert!(rig.transcript(id).is_file());
    assert_eq!(calls[1].1["last_assistant_message"], "Lantern is lit");
    let context = fs::read_to_string(rig.work().join(".fake-claude.context")).unwrap();
    assert_eq!(context, "peers note\n");
}

/// A child that is killed when dropped: a failed assertion doesn't leave fake-claude polling
/// for its gate forever.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `Wait` holds the script until its file exists; the hook after it runs only then.
#[test]
fn wait_holds_the_script_until_its_file_exists() {
    let rig = Rig::new(&[
        ("UserPromptSubmit", None, "before", true),
        ("Stop", None, "after", true),
    ]);
    let steps = [
        hook("UserPromptSubmit", json!({})),
        FakeStep::Wait {
            file: "gate".into(),
        },
        hook("Stop", json!({})),
        FakeStep::Exit,
    ];
    let mut child = KillOnDrop(
        rig.command(&steps, &[])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The recorder writes a call in pieces; it is whole once its line ends. The bound is
    // generous: a loaded machine (a Nix build beside a cargo run) took over 10 s here.
    let calls = rig.dir.path().join("calls");
    let before = wait_for(Duration::from_secs(30), || {
        fs::read_to_string(&calls)
            .ok()
            .filter(|t| t.ends_with('\n'))
    });
    assert!(before.is_some(), "the first hook never ran");
    assert_eq!(tags(&rig.calls()), ["before"]);
    // Held: a while later nothing more has run and it hasn't exited.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(tags(&rig.calls()), ["before"]);
    assert!(child.0.try_wait().unwrap().is_none());

    fs::write(rig.work().join("gate"), "").unwrap();
    assert!(child.0.wait().unwrap().success());
    assert_eq!(tags(&rig.calls()), ["before", "after"]);
}

/// A start that answers nothing still leaves the context file, empty: the agent got no note.
#[test]
fn a_silent_session_start_leaves_an_empty_context() {
    let rig = Rig::new(&[("SessionStart", None, "quiet", false)]);
    let out = rig.run(&[hook("SessionStart", json!({})), FakeStep::Exit], &[]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["quiet"]);
    let context = fs::read_to_string(rig.work().join(".fake-claude.context")).unwrap();
    assert_eq!(context, "");
}

#[test]
fn matchers_filter_by_tool_and_notification_type() {
    let rig = Rig::new(&[
        (
            "PreToolUse",
            Some("AskUserQuestion|ExitPlanMode"),
            "tool",
            true,
        ),
        ("Notification", Some("elicitation_dialog"), "note", true),
        ("PostToolUse", None, "all", true),
    ]);
    let out = rig.run(
        &[
            hook("PreToolUse", json!({"tool_name": "Bash"})),
            hook("PreToolUse", json!({"tool_name": "ExitPlanMode"})),
            hook("Notification", json!({"notification_type": "idle_prompt"})),
            hook(
                "Notification",
                json!({"notification_type": "elicitation_dialog"}),
            ),
            hook("PostToolUse", json!({"tool_name": "Bash"})),
            FakeStep::Exit,
        ],
        &[],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["tool", "note", "all"]);
    assert_eq!(calls[0].1["tool_name"], "ExitPlanMode");
    assert_eq!(calls[1].1["notification_type"], "elicitation_dialog");
}

#[test]
fn clear_rotates_the_session_id() {
    let rig = Rig::new(&[
        ("SessionStart", None, "start", false),
        ("SessionEnd", None, "end", true),
    ]);
    let out = rig.run(
        &[
            hook("SessionStart", json!({"source": "startup"})),
            FakeStep::Clear,
            FakeStep::Exit,
        ],
        &[],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["start", "end", "start", "end"]);
    let seen: Vec<_> = calls
        .iter()
        .map(|(_, p)| {
            (
                p["session_id"].as_str().unwrap(),
                p["source"].as_str().or(p["reason"].as_str()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (ID1, "startup"),
            (ID1, "clear"),
            (ID2, "clear"),
            (ID2, "prompt_input_exit")
        ]
    );
}

#[test]
fn a_prompt_argument_is_the_first_prompt() {
    let rig = Rig::new(&[("UserPromptSubmit", None, "prompt", true)]);
    let out = rig.run(
        &[FakeStep::Exit],
        &["--resume", ID2, "--name", "t", "--", "light the Lantern"],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["prompt"]);
    assert_eq!(calls[0].1["prompt"], "light the Lantern");
    assert_eq!(calls[0].1["session_id"], ID2);
}

/// `--plugin-dir` takes the word after it: a folder, never the first prompt.
#[test]
fn a_plugin_dir_is_no_prompt() {
    let rig = Rig::new(&[
        ("SessionStart", None, "start", false),
        ("UserPromptSubmit", None, "prompt", true),
    ]);
    let out = rig.run(
        &[hook("SessionStart", json!({})), FakeStep::Exit],
        &["--session-id", ID1, "--name", "t"],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["start"]);
    assert_eq!(calls[0].1["session_id"], ID1);
}

/// `--plugin-dir=X`, the one-word form, loads the plugin as `--plugin-dir X` does.
#[test]
fn a_plugin_dir_with_an_equals_sign_loads() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let out = rig
        .bare(&[hook("SessionStart", json!({})), FakeStep::Exit])
        .arg(format!("--plugin-dir={}", rig.plugin().display()))
        .args(["--session-id", ID1])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["start"]);
}

/// The bug moa's `--plugin-dir` fixes: an account whose `settings.json` `env` sets
/// `CLAUDE_CODE_PLUGIN_DIRS` to a folder of its own still runs the plugin moa passed on the
/// command line, and its own plugin too.
#[test]
fn an_accounts_settings_env_cannot_push_out_a_plugin_dir() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    rig.other_plugin_in_settings();
    let out = rig.run(
        &[hook("SessionStart", json!({})), FakeStep::Exit],
        &["--session-id", ID1],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["start", "other"]);
}

/// What moa did before: the plugin in `CLAUDE_CODE_PLUGIN_DIRS` alone. The account's
/// `settings.json` `env` sets that variable over the process's, as Claude Code does, and
/// moa's plugin never runs.
#[test]
fn a_settings_env_overrides_the_plugin_variable() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    rig.other_plugin_in_settings();
    let out = rig
        .bare(&[hook("SessionStart", json!({})), FakeStep::Exit])
        .args(["--session-id", ID1])
        .env("CLAUDE_CODE_PLUGIN_DIRS", rig.plugin())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["other"]);
}

/// Without the account's override, the variable's plugin runs: the double reads it as
/// Claude Code does.
#[test]
fn the_plugin_variable_alone_still_loads() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let out = rig
        .bare(&[hook("SessionStart", json!({})), FakeStep::Exit])
        .args(["--session-id", ID1])
        .env("CLAUDE_CODE_PLUGIN_DIRS", rig.plugin())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["start"]);
}

/// R34: a real Claude has a transcript by its first hook, so fake-claude writes one line
/// where Claude would, and names that file in its hooks.
#[test]
fn a_session_start_writes_a_synthetic_transcript() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let out = rig.run(
        &[
            hook("SessionStart", json!({"source": "startup"})),
            FakeStep::Clear,
            FakeStep::Exit,
        ],
        &["--session-id", ID1],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(tags(&calls), ["start", "start"]);
    for (id, (_, payload)) in [ID1, ID2].into_iter().zip(&calls) {
        assert_eq!(
            payload["transcript_path"].as_str().unwrap(),
            rig.transcript(id).to_str().unwrap()
        );
        assert_eq!(
            fs::read_to_string(rig.transcript(id)).unwrap(),
            "{\"type\":\"summary\",\"summary\":\"fake\"}\n"
        );
    }

    // `--resume` of a conversation with no transcript makes one, before any hook.
    let id = "00000000-0000-4000-8000-000000000003";
    let out = rig.run(&[FakeStep::Exit], &["--resume", id]);
    assert!(out.status.success(), "{out:?}");
    assert!(rig.transcript(id).is_file());

    // A transcript that is there already is left as it is.
    fs::write(rig.transcript(id), "kept\n").unwrap();
    let out = rig.run(
        &[
            hook("SessionStart", json!({"source": "resume"})),
            FakeStep::Exit,
        ],
        &["--resume", id],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(rig.transcript(id)).unwrap(), "kept\n");
}

/// With no `CLAUDE_CONFIG_DIR` the store is `$HOME/.claude`. A store outside the temp dir
/// (a developer's real `HOME`, inherited) is never written to. Both stores below are under
/// `/`, where a write would fail fake-claude, so a broken guard can't pass unseen.
#[test]
fn no_transcript_is_written_outside_the_temp_dir() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let home = PathBuf::from("/nonexistent-moa-test-home");
    let out = rig
        .command(
            &[hook("SessionStart", json!({})), FakeStep::Exit],
            &["--resume", ID1],
        )
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let slot = project_slot(&rig.work().canonicalize().unwrap());
    let path = home
        .join(".claude/projects")
        .join(slot)
        .join(format!("{ID1}.jsonl"));
    let calls = rig.calls();
    assert_eq!(
        calls[0].1["transcript_path"].as_str().unwrap(),
        path.to_str().unwrap()
    );
    assert!(!home.exists());

    // A store that leaves `/tmp` through `..` isn't inside it.
    let escape = PathBuf::from("/tmp/../nonexistent-moa-test-store");
    let out = rig
        .command(&[hook("SessionStart", json!({})), FakeStep::Exit], &[])
        .env("CLAUDE_CONFIG_DIR", &escape)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!escape.exists());
}

/// Call 29: the account's `settings.json` hooks run as Claude Code runs a shell-form hook
/// (the spike's `# moa-spike` tracker is one): the command through `/bin/sh -c`, the payload
/// on stdin, before the plugin's hooks for the same event. Their `SessionStart` output is
/// context too.
#[test]
fn fake_claude_runs_the_accounts_settings_hooks() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let store = rig.dir.path().join("config");
    fs::create_dir_all(&store).unwrap();
    // Shell syntax only a shell runs: `$0`, redirections, `;`, a trailing comment.
    let command = "printf '%s ' \"settings:$0\" >> \"$CALLS\"; cat >> \"$CALLS\"; \
                   echo >> \"$CALLS\"; echo 'settings note' # moa-spike";
    let settings = json!({"hooks": {
        "SessionStart": [{"hooks": [{"type": "command", "command": command, "timeout": 5}]}],
        "Notification": [{"matcher": "permission_prompt", "hooks": [
            {"type": "command", "command": command}]}],
    }});
    fs::write(store.join("settings.json"), settings.to_string()).unwrap();
    let out = rig.run(
        &[
            hook("SessionStart", json!({"source": "startup"})),
            hook("Notification", json!({"notification_type": "idle_prompt"})),
            hook(
                "Notification",
                json!({"notification_type": "permission_prompt"}),
            ),
            FakeStep::Exit,
        ],
        &["--session-id", ID1],
    );
    assert!(out.status.success(), "{out:?}");
    let calls = rig.calls();
    assert_eq!(
        tags(&calls),
        ["settings:/bin/sh", "start", "settings:/bin/sh"]
    );
    let (settings_start, plugin_start) = (&calls[0].1, &calls[1].1);
    assert_eq!(settings_start, plugin_start, "the same payload on stdin");
    assert_eq!(settings_start["hook_event_name"], "SessionStart");
    assert_eq!(settings_start["session_id"], ID1);
    assert_eq!(calls[2].1["notification_type"], "permission_prompt");
    let context = fs::read_to_string(rig.work().join(".fake-claude.context")).unwrap();
    assert_eq!(context, "settings note\npeers note\n");
}

/// Call 29: the spike's `moactl open` can't pass `--session-id`, so fake-claude takes its
/// conversation id from `.fake-claude.id` in its folder. An id given on the command line
/// still wins.
#[test]
fn fake_claude_takes_its_id_from_its_folder() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let id = "5b2f9c1e-7d3a-4e8b-9f60-1a2b3c4d5e6f";
    fs::write(rig.work().join(".fake-claude.id"), format!("{id}\n")).unwrap();
    let steps = [hook("SessionStart", json!({})), FakeStep::Exit];
    let out = rig.run(&steps, &[]);
    assert!(out.status.success(), "{out:?}");
    let out = rig.run(&steps, &["--resume", ID2]);
    assert!(out.status.success(), "{out:?}");
    let ids: Vec<_> = rig
        .calls()
        .iter()
        .map(|(_, p)| p["session_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, [id, ID2]);
    assert!(rig.transcript(id).is_file());
}

/// A `/clear` takes an id derived from the old one (its last part plus one), so two agents
/// that both `/clear` never share an id.
#[test]
fn a_clear_takes_an_id_derived_from_the_old_one() {
    let rig = Rig::new(&[("SessionStart", None, "start", false)]);
    let steps = [
        hook("SessionStart", json!({"source": "startup"})),
        FakeStep::Clear,
        FakeStep::Exit,
    ];
    for id in [ID1, "5b2f9c1e-7d3a-4e8b-9f60-1a2b3c4d5e6f"] {
        let out = rig.run(&steps, &["--session-id", id]);
        assert!(out.status.success(), "{out:?}");
    }
    let ids: Vec<_> = rig
        .calls()
        .iter()
        .map(|(_, p)| p["session_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        [
            ID1,
            ID2,
            "5b2f9c1e-7d3a-4e8b-9f60-1a2b3c4d5e6f",
            "5b2f9c1e-7d3a-4e8b-9f60-1a2b3c4d5e70"
        ]
    );
}

/// The store's `env` is the session's, as Claude sets it: an account hook and a command the
/// agent runs both see it. A hook with no command is skipped, not a crash.
#[test]
fn the_settings_env_reaches_hooks_and_runs() {
    let rig = Rig::new(&[]);
    let store = rig.dir.path().join("config");
    fs::create_dir_all(&store).unwrap();
    let command = "printf 'env:%s ' \"$MOA_RIG_LIMIT\" >> \"$CALLS\"; cat >> \"$CALLS\"; \
                   echo >> \"$CALLS\"";
    let settings = json!({
        "env": {"MOA_RIG_LIMIT": "work", "NOT_A_STRING": 1},
        "hooks": {"SessionStart": [{"hooks": [
            {"type": "command"},
            {"type": "command", "command": command},
        ]}]},
    });
    fs::write(store.join("settings.json"), settings.to_string()).unwrap();
    let run = FakeStep::Run {
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf '%s' \"$MOA_RIG_LIMIT\"".into(),
        ],
    };
    let out = rig.run(
        &[hook("SessionStart", json!({})), run, FakeStep::Exit],
        &["--session-id", ID1],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tags(&rig.calls()), ["env:work"]);
    let ran = fs::read_to_string(rig.work().join(".fake-claude.run")).unwrap();
    let ran: Value = serde_json::from_str(ran.trim()).unwrap();
    assert_eq!(ran["stdout"], "work", "{ran}");
}

/// A settings hook that outlives its `timeout` is killed, with what it started, as Claude
/// kills it, and what it said counts for nothing: the session goes on.
#[test]
fn a_settings_hook_is_killed_at_its_timeout() {
    let rig = Rig::new(&[]);
    let store = rig.dir.path().join("config");
    fs::create_dir_all(&store).unwrap();
    let pid = rig.dir.path().join("sleep.pid");
    let command = format!(
        "echo early; sleep 300 & echo $! > '{}'; wait; echo late",
        pid.display()
    );
    let settings = json!({"hooks": {"SessionStart": [{"hooks": [
        {"type": "command", "command": command, "timeout": 0.5},
    ]}]}});
    fs::write(store.join("settings.json"), settings.to_string()).unwrap();
    let start = std::time::Instant::now();
    let out = rig.run(
        &[hook("SessionStart", json!({})), FakeStep::Exit],
        &["--session-id", ID1],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
    let context = fs::read_to_string(rig.work().join(".fake-claude.context")).unwrap();
    assert_eq!(context, "");
    let sleep: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    let sleep = rustix::process::Pid::from_raw(sleep).unwrap();
    let gone = wait_for(Duration::from_secs(10), || {
        rustix::process::test_kill_process(sleep)
            .is_err()
            .then_some(())
    });
    assert!(gone.is_some(), "the hook's sleep still runs");
}
