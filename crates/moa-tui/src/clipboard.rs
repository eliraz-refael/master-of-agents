//! A copy out of a panel: the text, on stdin, to each program that keeps it (tmux's buffer,
//! and the system clipboard on macOS). It runs on its own thread, never in the panel's loop,
//! and tells how it went once every program is done.

use std::fmt::Display;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// How long one program has to take the text and exit before it is killed.
const DEADLINE: Duration = Duration::from_secs(3);

/// How often a running program is asked whether it has exited.
const POLL: Duration = Duration::from_millis(10);

/// How long, past a program's exit, its stdin's writer and stderr's reader have to finish,
/// however little of its deadline is left.
const GRACE: Duration = Duration::from_millis(100);

/// Held while a copy runs its programs: copies go one after another, so the last one asked
/// for is the one left in tmux's buffer and the clipboard.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The programs a copy goes to: tmux's buffer (`-w` also hands it to the terminal's
/// clipboard), and `pbcopy` on macOS.
pub fn commands(macos: bool) -> Vec<Vec<&'static str>> {
    let mut commands = vec![vec!["tmux", "load-buffer", "-w", "-"]];
    if macos {
        commands.push(vec!["pbcopy"]);
    }
    commands
}

/// Writes `text` to each of `commands`' stdin, in order, on a thread of its own, and waits for
/// each to exit, for at most 3 seconds each. `done` hears `Ok` if any of them worked, else the
/// first one's reason.
pub fn copy(
    text: String,
    commands: Vec<Vec<String>>,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    copy_by(text, commands, DEADLINE, done);
}

/// [`copy`], giving each program `deadline`.
fn copy_by(
    text: String,
    commands: Vec<Vec<String>>,
    deadline: Duration,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    thread::spawn(move || {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut first = None;
        let mut any = false;
        for command in &commands {
            match run(command, &text, deadline) {
                Ok(()) => any = true,
                Err(why) => {
                    first.get_or_insert(why);
                }
            }
        }
        done(match (any, first) {
            (true, _) => Ok(()),
            (false, Some(why)) => Err(why),
            (false, None) => Err("nothing to copy with".to_string()),
        });
    });
}

/// Runs `f` on a thread of its own; its result comes on the receiver.
fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// Runs `command` with `text` on its stdin, and waits for it to exit, for at most `deadline`;
/// then it is killed. Its reason, when it fails: its error's first line, if it said one, and
/// its exit status; or that it timed out.
///
/// Its stdin is written, and its stderr read, on threads of their own, so a program that stops
/// reading or fills its stderr can't hold the copy past `deadline`. Those threads end once
/// the pipes close: when the program, and anything it left running with them, exits.
fn run(command: &[String], text: &str, deadline: Duration) -> Result<(), String> {
    let Some((program, args)) = command.split_first() else {
        return Err("an empty command".to_string());
    };
    let failed = |why: &dyn Display| format!("{program}: {why}");
    let until = Instant::now() + deadline;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| failed(&e))?;
    let stdin = child.stdin.take();
    let text = text.to_string();
    // A program that exits without reading it breaks the pipe: its exit status says more.
    let wrote = on_thread(move || stdin.map_or(Ok(()), |mut s| s.write_all(text.as_bytes())));
    let stderr = child.stderr.take();
    let said = on_thread(move || {
        let mut said = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut said);
        }
        said
    });
    let status = loop {
        let why = match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => {
                thread::sleep(POLL);
                continue;
            }
            Ok(None) => failed(&"timed out"),
            Err(e) => failed(&e),
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(why);
    };
    let left = until.saturating_duration_since(Instant::now()).max(GRACE);
    if !status.success() {
        let said = said.recv_timeout(left).unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        let line = said.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(match line {
            Some(line) => failed(&format!("{line} ({status})")),
            None => failed(&status),
        });
    }
    match wrote.recv_timeout(left) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(failed(&e)),
        Err(_) => Err(failed(&"timed out")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{commands, copy, copy_by};

    /// A command that keeps its stdin in `file`.
    fn keep_in(file: &Path) -> Vec<String> {
        let line = format!("cat > '{}'", file.display());
        vec!["sh".into(), "-c".into(), line]
    }

    fn fails() -> Vec<String> {
        vec!["false".into()]
    }

    /// What `done` hears from copying `text` with `commands`.
    fn copied(text: &str, commands: Vec<Vec<String>>) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        copy(text.to_string(), commands, move |r| tx.send(r).unwrap());
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    /// What `done` hears from copying `text` with `commands`, each given `deadline`.
    fn copied_by(text: &str, commands: Vec<Vec<String>>, deadline: Duration) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        copy_by(text.to_string(), commands, deadline, move |r| {
            tx.send(r).unwrap()
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn sh(line: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), line.into()]
    }

    fn dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("moa-copy")
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn a_copy_goes_to_tmux_and_on_macos_to_pbcopy() {
        let tmux = vec!["tmux", "load-buffer", "-w", "-"];
        assert_eq!(commands(true), vec![tmux.clone(), vec!["pbcopy"]]);
        assert_eq!(commands(false), vec![tmux]);
    }

    #[test]
    fn the_text_goes_on_stdin_exactly() {
        let dir = dir();
        let file = dir.path().join("copied");
        let text = "one  line\n  two ✓\n\nlast";
        assert_eq!(copied(text, vec![keep_in(&file)]), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn a_copy_nothing_took_says_why() {
        let err = copied("text", vec![fails()]).unwrap_err();
        assert!(err.contains("exit status"), "{err}");
    }

    #[test]
    fn a_failure_says_what_the_program_said() {
        let err = copied("text", vec![sh("echo oops >&2; exit 3")]).unwrap_err();
        assert!(err.contains("oops") && err.contains("exit status"), "{err}");
    }

    #[test]
    fn a_program_that_isnt_there_is_a_failure() {
        let err = copied("text", vec![vec!["/nonexistent/x".into()]]).unwrap_err();
        assert!(err.starts_with("/nonexistent/x: "), "{err}");
    }

    #[test]
    fn a_copy_with_no_program_fails() {
        assert_eq!(copied("text", vec![]), Err("nothing to copy with".into()));
    }

    /// A program that hangs is given up on at its deadline, and the next one still runs.
    #[test]
    fn a_hung_program_times_out() {
        let short = Duration::from_millis(300);
        let started = std::time::Instant::now();
        let err = copied_by("text", vec![sh("exec sleep 30")], short).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));

        let dir = dir();
        let file = dir.path().join("copied");
        let commands = vec![sh("exec sleep 30"), keep_in(&file)];
        assert_eq!(
            copied_by("text", commands, Duration::from_millis(1500)),
            Ok(())
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    }

    /// A program that stops reading with the pipe full can't hold the copy past its
    /// deadline either.
    #[test]
    fn a_program_that_stops_reading_times_out() {
        let text = "x".repeat(1 << 20);
        let err =
            copied_by(&text, vec![sh("exec sleep 30")], Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn one_program_that_took_it_is_enough() {
        let dir = dir();
        let file = dir.path().join("copied");
        assert_eq!(copied("text", vec![fails(), keep_in(&file)]), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    }
}
