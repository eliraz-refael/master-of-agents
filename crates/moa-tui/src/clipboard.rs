//! A copy out of a panel: the text, on stdin, to each program that keeps it (tmux's buffer,
//! and the system clipboard on macOS). It runs on its own thread, never in the panel's loop,
//! and tells how it went once every program is done.

use std::io::Write;
use std::process::{Command, Stdio};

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
/// each to exit. `done` hears `Ok` if any of them worked, else the first one's reason.
pub fn copy(
    text: String,
    commands: Vec<Vec<String>>,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut first = None;
        let mut any = false;
        for command in &commands {
            match run(command, &text) {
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

/// Runs `command` with `text` on its stdin, and waits for it. Its reason, when it fails: its
/// error's first line, if it said one, and its exit status.
fn run(command: &[String], text: &str) -> Result<(), String> {
    let Some((program, args)) = command.split_first() else {
        return Err("an empty command".to_string());
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    // A program that exits without reading it breaks the pipe: its exit status says more.
    let wrote = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(text.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said = stderr.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(match said {
            Some(line) => format!("{program}: {line} ({})", output.status),
            None => format!("{program}: {}", output.status),
        });
    }
    wrote.map_err(|e| format!("{program}: {e}"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{commands, copy};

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
    fn one_program_that_took_it_is_enough() {
        let dir = dir();
        let file = dir.path().join("copied");
        assert_eq!(copied("text", vec![fails(), keep_in(&file)]), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    }
}
