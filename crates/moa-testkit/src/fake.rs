//! What the agent stand-ins (`fake-claude`, `fake-codex`) share: where they may write, how
//! they run a hook, how they read their script, and how they take what is pasted into their
//! pane and run a command from it.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::FakeStep;

/// What a terminal sends around a paste once bracketed paste is on, and what turns it on.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const BRACKETED_PASTE_ON: &[u8] = b"\x1b[?2004h";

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

/// The pane's input as an agent's prompt box takes it: raw (every byte as it comes, nothing
/// echoed), and bracketed paste on, so a paste arrives between [`PASTE_START`] and
/// [`PASTE_END`]. Only when stdin is a terminal.
pub fn prompt_box() {
    let stdin = std::io::stdin();
    let Ok(mut mode) = rustix::termios::tcgetattr(&stdin) else {
        return;
    };
    mode.make_raw();
    rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &mode)
        .expect("raw mode");
    let mut out = std::io::stdout();
    out.write_all(BRACKETED_PASTE_ON)
        .expect("bracketed paste on");
    out.flush().expect("flush");
}

/// The text of the first paste in `typed` that an Enter (`\r` or `\n`) follows, its line
/// breaks as `\n`, and how many bytes of `typed` it took, up to that Enter.
fn paste_then_enter(typed: &[u8]) -> Option<(String, usize)> {
    let start = find(typed, PASTE_START)? + PASTE_START.len();
    let end = start + find(&typed[start..], PASTE_END)?;
    let after = end + PASTE_END.len();
    let enter = after
        + typed[after..]
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))?;
    let text = String::from_utf8_lossy(&typed[start..end])
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    Some((text, enter + 1))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The next paste the pane sends with an Enter after it ([`paste_then_enter`]); waits for it,
/// and leaves in `typed` whatever came after it, for the next. A pane that closes its input
/// leaves the stand-in sitting there.
pub fn next_paste(typed: &mut Vec<u8>) -> String {
    let mut stdin = std::io::stdin().lock();
    let mut buf = [0u8; 4096];
    loop {
        if let Some((text, used)) = paste_then_enter(typed) {
            typed.drain(..used);
            return text;
        }
        match stdin.read(&mut buf) {
            Ok(0) => hang(),
            Ok(n) => typed.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => panic!("reading the pane: {e}"),
        }
    }
}

/// [`FakeStep::Run`]: `argv` in `cwd`, with the process's environment plus `env` and no
/// input, as an agent's Bash tool runs a command. A line of `run_file` (a name in `cwd`)
/// says what it printed and how it exited, written whole before the pane shows any of it,
/// so a test that saw the pane can read the line. Then the pane shows what it printed and
/// `exit <code>` (line breaks as `\r\n`, so a raw prompt box shows them too).
pub fn run_command(argv: &[String], cwd: &Path, env: &[(String, String)], run_file: &str) {
    let (exe, args) = argv.split_first().expect("run needs a command");
    let out = Command::new(exe)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("run {argv:?}: {e}"));
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    let code = out.status.code();
    let line = json!({"argv": argv, "code": code, "stdout": stdout, "stderr": stderr});
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join(run_file))
        .and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()))
        .expect("write the run");
    let shown = format!(
        "{stdout}{stderr}exit {}\n",
        code.map_or_else(|| "-".into(), |c| c.to_string())
    );
    let mut pane = std::io::stdout();
    pane.write_all(shown.replace('\n', "\r\n").as_bytes())
        .expect("show the run");
    pane.flush().expect("flush");
}
