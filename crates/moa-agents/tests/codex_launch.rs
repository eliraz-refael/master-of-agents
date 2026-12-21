//! The flags a Codex session starts with.

use moa_agents::codex::{EVENTS, launch_flags};
use std::path::Path;

const EXE: &str = "/opt/moa/bin/moa";

fn hook_flag(event: &str, timing: &str) -> [String; 2] {
    [
        "-c".to_string(),
        format!(
            "hooks.{event}=[{{hooks=[{{type=\"command\",command=\"{EXE} hook codex\",{timing}}}]}}]"
        ),
    ]
}

#[test]
fn the_flags_are_exactly_these() {
    let mut want: Vec<String> = [
        "--no-daemon",
        "--no-alt-screen",
        "--dangerously-bypass-hook-trust",
    ]
    .map(String::from)
    .to_vec();
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PermissionRequest",
        "PreToolUse",
        "PostToolUse",
        "PreModelRequest",
        "PostModelRequest",
        "Stop",
        "Interrupt",
    ] {
        let timing = match event {
            "SessionStart" => "timeout=5",
            "Interrupt" => "timeout=3",
            _ => "async=true",
        };
        want.extend(hook_flag(event, timing));
    }
    want.extend(["-c", "check_for_update_on_startup=false"].map(String::from));
    assert_eq!(launch_flags(Path::new(EXE)), want);
}

/// The `-c hooks.<event>=<value>` value of each event, in `EVENTS`' order.
fn values(flags: &[String]) -> Vec<(String, String)> {
    EVENTS
        .iter()
        .map(|e| {
            let prefix = format!("hooks.{e}=");
            let v = flags
                .iter()
                .zip(flags.iter().skip(1))
                .find(|(c, w)| *c == "-c" && w.starts_with(&prefix))
                .unwrap_or_else(|| panic!("no flag for {e}"))
                .1[prefix.len()..]
                .to_string();
            (e.to_string(), v)
        })
        .collect()
}

fn command_of(v: &toml::Table) -> &toml::Table {
    v["v"][0]["hooks"][0].as_table().unwrap()
}

#[test]
fn every_hook_flag_is_toml_codex_reads() {
    for (event, v) in values(&launch_flags(Path::new(EXE))) {
        let table: toml::Table = toml::from_str(&format!("v = {v}")).unwrap();
        let hook = command_of(&table);
        assert_eq!(hook["type"].as_str(), Some("command"), "{event}");
        assert_eq!(
            hook["command"].as_str(),
            Some("/opt/moa/bin/moa hook codex")
        );
        match event.as_str() {
            "SessionStart" => assert_eq!(hook["timeout"].as_integer(), Some(5)),
            "Interrupt" => assert_eq!(hook["timeout"].as_integer(), Some(3)),
            _ => assert_eq!(hook["async"].as_bool(), Some(true), "{event}"),
        }
    }
}

#[test]
fn a_moa_path_with_spaces_and_quotes_survives_toml_and_the_shell() {
    let exe = "/tmp/my moa/\"q\"/moa";
    for (_, v) in values(&launch_flags(Path::new(exe))) {
        let table: toml::Table = toml::from_str(&format!("v = {v}")).unwrap();
        let command = command_of(&table)["command"].as_str().unwrap();
        assert_eq!(shell_words::split(command).unwrap(), [exe, "hook", "codex"]);
    }
}

#[test]
fn no_flag_trusts_a_folder_or_names_a_session() {
    for word in launch_flags(Path::new(EXE)) {
        for bad in ["projects", "--session-id", "--name"] {
            assert!(!word.contains(bad), "{word}");
        }
    }
}

#[test]
fn unsubscribed_events_have_no_hook() {
    for word in launch_flags(Path::new(EXE)) {
        for bad in [
            "SessionEnd",
            "SubagentStart",
            "SubagentStop",
            "PreCompact",
            "PostCompact",
        ] {
            assert!(!word.contains(bad), "{word}");
        }
    }
}
