//! Codex's hook payloads, normalized. The fixtures are the experiment's recorded payloads
//! made anonymous (made-up ids, paths, model and text; the keys and structure as recorded).
//! Two are built, not recorded: `post_model_request_failed` (no failure was seen) and
//! `subagent_permission_request` (no subagent's permission request was seen).

use std::path::Path;

use moa_agents::claude;
use moa_agents::codex::normalize;
use moa_core::UtcMs;
use moa_core::codex::REPLY_MARK;
use moa_core::hook::{HOOK_LINE_V, HookEnv, HookEnvelope, HookKind, HookLine, StartSource};
use moa_core::model::AgentKind;
use serde_json::{Value, json};

const CONV: &str = "01b00000-0000-7000-8000-000000000001";
const A1: &str = "01b00000-0000-7000-8000-0000000000a1";
const A2: &str = "01b00000-0000-7000-8000-0000000000a2";
const B1: &str = "01b00000-0000-7000-8000-0000000000b1";

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/codex")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn line(payload: Value) -> HookLine {
    HookLine {
        v: HOOK_LINE_V,
        agent: AgentKind::Codex,
        at_ns: 1_700_000_000_123_456_789,
        pid: 4242,
        seq: 7,
        env: HookEnv::default(),
        payload,
    }
}

fn kind_of(payload: Value) -> Option<HookKind> {
    normalize(&line(payload)).map(|e| e.kind)
}

fn fixture_kind(name: &str) -> Option<HookKind> {
    kind_of(fixture(name))
}

/// A fixture with `agent_id` added: the same event, from a subagent.
fn from_subagent(name: &str) -> Value {
    let mut payload = fixture(name);
    payload["agent_id"] = json!(B1);
    payload
}

fn s(t: &str) -> String {
    t.to_string()
}

#[test]
fn each_main_thread_event_normalizes() {
    let started = |source| Some(HookKind::SessionStarted { source });
    let cases = [
        ("session_start", started(StartSource::Startup)),
        ("session_start_new", started(StartSource::Startup)),
        ("session_start_clear", started(StartSource::Clear)),
        ("session_start_fork", started(StartSource::Fork)),
        ("session_start_resume", started(StartSource::Resume)),
        (
            "user_prompt_submit",
            Some(HookKind::Prompted {
                turn: s(A1),
                prompt: s("tidy the notes"),
            }),
        ),
        (
            "user_prompt_submit_steer",
            Some(HookKind::Prompted {
                turn: s(A2),
                prompt: s("also check the docs"),
            }),
        ),
        (
            "permission_request",
            Some(HookKind::NeedsPermission { tool: s("Bash") }),
        ),
        (
            "pre_tool_use_question",
            Some(HookKind::NeedsAnswer {
                what: s("Red or blue?"),
            }),
        ),
        ("post_tool_use_question", Some(HookKind::NeedsCleared)),
        ("post_tool_use_bash", Some(HookKind::NeedsCleared)),
        ("pre_model_request", Some(HookKind::NeedsCleared)),
        ("post_model_request", None),
        (
            "post_model_request_failed",
            Some(HookKind::TurnFailed {
                error: s("the model was unreachable"),
            }),
        ),
        (
            "stop",
            Some(HookKind::TurnEnded {
                last_message: s("All tidy."),
            }),
        ),
        (
            "stop_null_message",
            Some(HookKind::TurnEnded {
                last_message: s(""),
            }),
        ),
        ("interrupt", Some(HookKind::TurnInterrupted)),
        ("pre_tool_use_bash", None),
        ("pre_tool_use_clocksleep", None),
    ];
    for (name, want) in cases {
        assert_eq!(fixture_kind(name), want, "{name}");
    }
    // A reply is a prompt like any other, and the core tells it by its mark.
    let Some(HookKind::Prompted { prompt, .. }) = fixture_kind("user_prompt_submit_reply") else {
        panic!("a reply is a prompt");
    };
    assert!(prompt.starts_with(REPLY_MARK));
}

#[test]
fn what_moa_doesnt_subscribe_is_dropped() {
    for name in ["session_end_left_behind", "subagent_start", "subagent_stop"] {
        assert_eq!(fixture_kind(name), None, "{name}");
    }
}

#[test]
fn a_subagents_events_are_marked_and_never_move_the_turn() {
    assert_eq!(
        fixture_kind("subagent_pre_model_request"),
        Some(HookKind::SubagentCleared { thread: s(B1) })
    );
    assert_eq!(fixture_kind("subagent_post_model_request"), None);
    assert_eq!(
        fixture_kind("subagent_permission_request"),
        Some(HookKind::SubagentNeedsPermission {
            thread: s(B1),
            tool: s("Bash"),
        })
    );
    for name in ["stop", "user_prompt_submit", "session_start"] {
        assert_eq!(kind_of(from_subagent(name)), None, "{name}");
    }
}

#[test]
fn a_subagents_tool_events_clear_or_ask() {
    assert_eq!(
        kind_of(from_subagent("post_tool_use_bash")),
        Some(HookKind::SubagentCleared { thread: s(B1) })
    );
    assert_eq!(
        kind_of(from_subagent("pre_tool_use_question")),
        Some(HookKind::NeedsAnswer {
            what: s("Red or blue?"),
        })
    );
    assert_eq!(kind_of(from_subagent("pre_tool_use_bash")), None);
}

#[test]
fn the_reviewers_events_change_nothing() {
    for name in [
        "reviewer_pre_model_request",
        "reviewer_pre_tool_use",
        "reviewer_post_tool_use",
    ] {
        assert_eq!(fixture_kind(name), None, "{name}");
    }
}

#[test]
fn env_fields_fill_the_envelope() {
    let mut l = line(fixture("stop"));
    l.env = HookEnv {
        moa_session: Some("slot-1".into()),
        moa_brain: Some("work".into()),
        codex_home: Some("/tmp/codex-c".into()),
        tmux: Some("/tmp/tmux-501/moa,4100,0".into()),
        tmux_pane: Some("%5".into()),
        ..HookEnv::default()
    };
    assert_eq!(
        normalize(&l).unwrap(),
        HookEnvelope {
            agent: AgentKind::Codex,
            slot: Some("slot-1".into()),
            pane: Some("%5".into()),
            tmux_socket: Some("/tmp/tmux-501/moa".into()),
            brain: Some("work".into()),
            store_dir: Some("/tmp/codex-c".into()),
            conversation_id: s(CONV),
            kind: HookKind::TurnEnded {
                last_message: s("All tidy."),
            },
            at: UtcMs(1_700_000_000_123),
            at_ns: 1_700_000_000_123_456_789,
            pid: 4242,
            seq: 7,
            cwd: Some("/tmp/lantern".into()),
            transcript_path: Some(format!(
                "/tmp/codex-c/sessions/2026/01/01/rollout-2026-01-01T09-00-00-{CONV}.jsonl"
            )),
        }
    );
}

#[test]
fn a_line_with_no_conversation_or_another_version_is_dropped() {
    let mut other = line(fixture("stop"));
    other.v = 2;
    assert_eq!(normalize(&other), None);
    let mut payload = fixture("stop");
    payload["session_id"] = json!("");
    assert_eq!(kind_of(payload), None);
    let mut payload = fixture("stop");
    payload.as_object_mut().unwrap().remove("session_id");
    assert_eq!(kind_of(payload), None);
}

#[test]
fn a_failed_request_without_error_text_says_so() {
    let failed = |error: Value| {
        let mut payload = fixture("post_model_request_failed");
        payload["error"] = error;
        kind_of(payload)
    };
    let said = |error: &str| Some(HookKind::TurnFailed { error: s(error) });
    assert_eq!(failed(Value::Null), said("the model request failed"));
    assert_eq!(failed(json!({"message": "x"})), said("x"));
    assert_eq!(failed(json!({})), said("the model request failed"));
    assert_eq!(failed(json!("")), said("the model request failed"));
    assert_eq!(
        failed(json!({"message": ""})),
        said("the model request failed")
    );
}

#[test]
fn a_cut_prompt_keeps_its_turn() {
    let payload = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": CONV,
        "turn_id": A1,
        "moa_cut": true,
    });
    assert_eq!(
        kind_of(payload),
        Some(HookKind::Prompted {
            turn: s(A1),
            prompt: s(""),
        })
    );
}

#[test]
fn the_dispatch_picks_the_normalizer_by_agent() {
    let mut claude_line = line(json!({
        "hook_event_name": "Stop",
        "session_id": "conv-1",
        "last_assistant_message": "All tidy.",
    }));
    claude_line.agent = AgentKind::Claude;
    assert_eq!(
        moa_agents::normalize(&claude_line),
        claude::normalize(&claude_line, &claude::last_assistant_text)
    );
    assert!(moa_agents::normalize(&claude_line).is_some());

    // The same payload goes by Codex's rules under Codex, and Claude's under Claude.
    let mut interrupt = line(fixture("interrupt"));
    assert_eq!(
        moa_agents::normalize(&interrupt).map(|e| e.kind),
        Some(HookKind::TurnInterrupted)
    );
    interrupt.agent = AgentKind::Claude;
    assert_eq!(moa_agents::normalize(&interrupt), None);
}

#[test]
fn a_claude_line_has_no_codex_home_on_the_wire() {
    let claude_line = HookLine {
        agent: AgentKind::Claude,
        ..line(json!({}))
    };
    let wire = serde_json::to_string(&claude_line).unwrap();
    assert!(!wire.contains("codex_home"), "{wire}");
    let mut value: Value = serde_json::from_str(&wire).unwrap();
    value["env"].as_object_mut().unwrap().remove("codex_home");
    let back: HookLine = serde_json::from_value(value).unwrap();
    assert_eq!(back.env.codex_home, None);
}
