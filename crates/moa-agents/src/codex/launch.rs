//! The flags a Codex session starts with: its tracking hooks on the command line, so moa
//! writes nothing into a Codex folder.

use std::path::Path;

/// The events moa subscribes to, by Codex's names.
pub const EVENTS: [&str; 9] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PreToolUse",
    "PostToolUse",
    "PreModelRequest",
    "PostModelRequest",
    "Stop",
    "Interrupt",
];

/// The one setting a hook differs by: these two wait for the hook, with a timeout in
/// seconds; every other event's hook runs `async`.
fn timing(event: &str) -> String {
    match event {
        "SessionStart" => "timeout=5".to_string(),
        "Interrupt" => "timeout=3".to_string(),
        _ => "async=true".to_string(),
    }
}

/// The flags every Codex session is started with, for the moa program at `exe`.
pub fn launch_flags(exe: &Path) -> Vec<String> {
    let command = format!("{} hook codex", shell_words::quote(&exe.to_string_lossy()));
    // A TOML basic string, escaped by the toml crate.
    let command = toml::Value::String(command).to_string();
    let mut flags: Vec<String> = [
        "--no-daemon",
        "--no-alt-screen",
        "--dangerously-bypass-hook-trust",
    ]
    .map(String::from)
    .to_vec();
    for event in EVENTS {
        let timing = timing(event);
        flags.push("-c".to_string());
        flags.push(format!(
            "hooks.{event}=[{{hooks=[{{type=\"command\",command={command},{timing}}}]}}]"
        ));
    }
    flags.push("-c".to_string());
    flags.push("check_for_update_on_startup=false".to_string());
    flags
}
