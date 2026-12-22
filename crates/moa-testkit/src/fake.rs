//! What the agent stand-ins (`fake-claude`, `fake-codex`) share: where they may write, how
//! they run a hook, and how they read their script.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::FakeStep;

/// Whether `path` is inside the temp dir or `/tmp`, so a stand-in may write there. A path
/// with `..` in it never is, and neither is a temp dir of `/`. A run that inherited a
/// developer's real `HOME` can't touch their agent's folder.
pub fn in_temp(path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    [std::env::temp_dir(), PathBuf::from("/tmp")]
        .into_iter()
        .flat_map(|root| {
            let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
            [root, canonical]
        })
        .filter(|root| root.parent().is_some())
        .any(|root| path.starts_with(root))
}

/// The steps of the script file named by the environment variable `var`, else `default_file`
/// in the current folder; `None` when there is no such file.
pub fn load_script(var: &str, default_file: &str) -> Option<Vec<FakeStep>> {
    let path = std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default_file));
    let text = fs::read_to_string(&path).ok()?;
    Some(
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str(l).unwrap_or_else(|e| panic!("bad script line {l:?}: {e}"))
            })
            .collect(),
    )
}

/// Run one hook `command` with `env` added to the process's, feed it `stdin`, and wait, at
/// most `timeout`: then it is killed, everything it started with it, and what it said
/// counts for nothing, as Claude and Codex do. Returns what it printed, empty when it was
/// killed.
pub fn run_hook(
    mut command: Command,
    stdin: &str,
    env: &[(String, String)],
    timeout: Option<Duration>,
) -> Vec<u8> {
    command
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if timeout.is_some() {
        // Its own group, so a kill at the timeout ends what it started too.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
    }
    let mut child = command
        .spawn()
        .unwrap_or_else(|e| panic!("hook {command:?}: {e}"));
    let mut pipe = child.stdin.take().expect("stdin");
    let mut stdout = child.stdout.take().expect("stdout");
    let (said_tx, said_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = stdout.read_to_end(&mut said);
        let _ = said_tx.send(said);
    });
    let start = std::time::Instant::now();
    let _ = pipe.write_all(stdin.as_bytes());
    drop(pipe);
    let ended = match timeout {
        None => {
            child.wait().expect("hook");
            true
        }
        Some(limit) => loop {
            if child.try_wait().expect("hook").is_some() {
                break true;
            }
            if start.elapsed() >= limit {
                let group = i32::try_from(child.id())
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                    .expect("a hook's pid");
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                let _ = child.wait();
                break false;
            }
            std::thread::sleep(Duration::from_millis(10));
        },
    };
    // Once killed, what the hook said is dropped unread: its pipe may stay open in a
    // process that left its group. A hook that ended but left something running with its
    // stdout open is read only until its timeout.
    match (ended, timeout) {
        (false, _) => Vec::new(),
        (true, None) => said_rx.recv().expect("hook output"),
        (true, Some(limit)) => said_rx
            .recv_timeout(limit.saturating_sub(start.elapsed()))
            .unwrap_or_default(),
    }
}

/// Sits there forever, as an idle agent does.
pub fn hang() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Waits until `path` exists ([`FakeStep::Wait`]).
pub fn wait_for_file(path: &Path) {
    while !path.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
}
