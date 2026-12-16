//! A child process's end and its stderr: a reaper that reports the exit while the pid is
//! still the child's, signals that never reach a reused pid, stderr read line by line, and a
//! child run to its end within a time limit.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt as _, BufReader};
use tokio::process::{ChildStderr, ChildStdout};
use tokio::sync::{oneshot, watch};

use crate::spawn::Spawner;
use crate::sys::{kill_group, wait_exited};

/// A child's exit, seen by a thread of its own: a flag that goes up once the child has
/// exited, raised while the pid is still the child's (a zombie), and only then the reap. So
/// [`Reaper::kill_unless_exited`] never signals a pid that has been given to another process.
#[derive(Clone, Debug)]
pub struct Reaper {
    pid: u32,
    exited: watch::Receiver<bool>,
    /// How it exited, once reaped; `None` until then, and for good if the reap failed.
    status: watch::Receiver<Option<ExitStatus>>,
}

impl Reaper {
    /// Watches `child` until it exits and reaps it. `on_exit` runs once it has exited, just
    /// before the flag goes up: while the pid (and its process group) can't have been reused,
    /// except after a wait that failed (see [`after_wait`]).
    pub fn watch(mut child: Child, on_exit: impl FnOnce() + Send + 'static) -> Reaper {
        let pid = child.id();
        let (exit_tx, exited) = watch::channel(false);
        let (status_tx, status) = watch::channel(None);
        std::thread::spawn(move || {
            after_wait(
                wait_exited(pid),
                || {
                    on_exit();
                    let _ = exit_tx.send(true);
                },
                || {
                    let _ = status_tx.send(child.wait().ok());
                },
            );
        });
        Reaper {
            pid,
            exited,
            status,
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Waits for the exit to be reported.
    pub async fn exited(&self) {
        let mut exited = self.exited.clone();
        // An error means the reaper thread is gone, and so is the child.
        let _ = exited.wait_for(|gone| *gone).await;
    }

    /// Waits for the child to be reaped: how it exited, or `None` when the reap failed.
    pub async fn status(&self) -> Option<ExitStatus> {
        let mut status = self.status.clone();
        // An error means the reaper thread is gone without a status.
        let _ = status.wait_for(Option::is_some).await;
        *status.borrow()
    }

    /// Runs `kill` with the pid only while the exit has not been reported, so a reused pid
    /// is never signalled: `kill_term`, or `kill_group` for the child's process group.
    pub fn kill_unless_exited(&self, kill: impl FnOnce(u32)) {
        // The read guard is held across the kill (R28): the reaper's `send(true)` waits for it,
        // and so does the reap after that, so the pid can't be reaped and reused between the
        // look and the signal.
        let seen = self.exited.borrow();
        if !*seen {
            kill(self.pid);
        }
        drop(seen);
    }
}

/// The reaper's steps once `wait_exited` has returned (it retries an interrupted wait
/// itself): `flag` raises the exited flag, `reap` reaps the child.
/// - Seen exited: the flag goes up while the pid is still the child's (a zombie), then the
///   child is reaped.
/// - The wait failed: nothing says the child has exited. It is reaped first (a blocking
///   wait), and only then is the flag raised, so the flag never says "exited" of a child
///   that still runs. A pid reused in between would be the one gap, as before `WNOWAIT`.
pub fn after_wait(waited: io::Result<()>, flag: impl FnOnce(), reap: impl FnOnce()) {
    match waited {
        Ok(()) => {
            flag();
            reap();
        }
        Err(e) => {
            tracing::warn!("a child's reaper couldn't watch for its exit: {}", e.kind());
            reap();
            flag();
        }
    }
}

/// What a child run by [`run_within`] wrote, and how it exited (`None` when that couldn't be
/// read).
#[derive(Debug)]
pub struct Ran {
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Ran {
    /// Whether it exited 0.
    pub fn success(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }
}

/// How long a child [`run_within`] cut at its limit has, after `SIGTERM`, before `SIGKILL`.
const CUT_GRACE: Duration = Duration::from_secs(1);

/// Runs `cmd`, started by `spawner` in a process group of its own, to its end, reading its
/// stdout and stderr (the first `max` bytes of each kept, the rest read and dropped, so a
/// chatty child never blocks on a full pipe). `None` when that takes longer than `limit`: the
/// group is then sent `SIGTERM` (git, for one, removes its lock files on it), and `SIGKILL` if
/// its leader is still there `CUT_GRACE` later; and once the leader of a cut group has exited,
/// what is left of its group is sent `SIGKILL`, so nothing it started outlives it. Signals go
/// only while the leader is unreaped, so the group's id can't have been reused.
pub async fn run_within(
    spawner: &Spawner,
    cmd: &mut Command,
    limit: Duration,
    max: u64,
) -> io::Result<Option<Ran>> {
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = spawner.spawn(cmd)?;
    let pid = child.id();
    let pipes = (child.stdout.take(), child.stderr.take());
    let cut = Arc::new(AtomicBool::new(false));
    let reaper = Reaper::watch(child, {
        let cut = Arc::clone(&cut);
        move || {
            if cut.load(Ordering::SeqCst) {
                kill_group(pid, libc::SIGKILL);
            }
        }
    });
    let stdout = pipes.0.map(ChildStdout::from_std).transpose();
    let stderr = pipes.1.map(ChildStderr::from_std).transpose();
    let (Ok(stdout), Ok(stderr)) = (stdout, stderr) else {
        cut.store(true, Ordering::SeqCst);
        reaper.kill_unless_exited(|group| kill_group(group, libc::SIGKILL));
        return Err(io::Error::other("the child's pipes couldn't be read"));
    };
    let ran = async {
        let (stdout, stderr) = tokio::join!(kept(stdout, max), kept(stderr, max));
        let status = reaper.status().await;
        Ran {
            status,
            stdout,
            stderr,
        }
    };
    match tokio::time::timeout(limit, ran).await {
        Ok(ran) => Ok(Some(ran)),
        Err(_) => {
            cut.store(true, Ordering::SeqCst);
            reaper.kill_unless_exited(|group| kill_group(group, libc::SIGTERM));
            if tokio::time::timeout(CUT_GRACE, reaper.exited())
                .await
                .is_err()
            {
                reaper.kill_unless_exited(|group| kill_group(group, libc::SIGKILL));
            }
            Ok(None)
        }
    }
}

/// The first `max` bytes `pipe` gives, read to its end.
async fn kept(pipe: Option<impl AsyncRead + Unpin>, max: u64) -> Vec<u8> {
    let mut kept = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = (&mut pipe).take(max).read_to_end(&mut kept).await;
        let _ = tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await;
    }
    kept
}

/// Reads stderr to its end, handing back the first line and discarding the rest.
pub fn first_stderr_line(stderr: ChildStderr) -> oneshot::Receiver<String> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    each_stderr_line(stderr, move |line| {
        if let Some(tx) = tx.take() {
            let _ = tx.send(line);
        }
    });
    rx
}

/// The most of one stderr line held at once, in bytes: a longer line is handed on in pieces
/// of this size, so a child that never writes a newline can't grow the buffer without end.
const STDERR_LINE_MAX: u64 = 64 * 1024;

/// Reads stderr to its end, handing `each` every line, without its line ending (a line longer
/// than [`STDERR_LINE_MAX`] comes in pieces). Bytes that aren't UTF-8 become U+FFFD, so a bad
/// byte never stops the reading (and so never leaves the child blocked on a full pipe).
pub fn each_stderr_line(stderr: ChildStderr, mut each: impl FnMut(String) + Send + 'static) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let mut piece = (&mut reader).take(STDERR_LINE_MAX);
            match piece.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            each(String::from_utf8_lossy(line).into_owned());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order of the reaper's steps after a wait that came back with `waited`.
    fn reaper_steps(waited: io::Result<()>) -> Vec<&'static str> {
        let steps = std::cell::RefCell::new(Vec::new());
        after_wait(
            waited,
            || steps.borrow_mut().push("flag"),
            || steps.borrow_mut().push("reap"),
        );
        steps.into_inner()
    }

    #[test]
    fn a_seen_exit_is_flagged_before_the_reap() {
        assert_eq!(reaper_steps(Ok(())), ["flag", "reap"]);
    }

    /// Code review (b1): a wait that failed says nothing about the child, so the flag waits
    /// for the reap: never a false "exited" for a child that still runs.
    #[test]
    fn a_failed_wait_reaps_before_it_flags() {
        let failed = io::Error::from(io::ErrorKind::InvalidInput);
        assert_eq!(reaper_steps(Err(failed)), ["reap", "flag"]);
    }

    /// A child run to its end: what it wrote to each pipe, and how it exited.
    #[tokio::test]
    async fn a_child_run_within_its_limit_says_what_it_wrote() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "printf out; printf err >&2; exit 3"])
            .stdin(Stdio::null());
        let ran = run_within(&Spawner, &mut cmd, Duration::from_secs(10), 2)
            .await
            .unwrap()
            .expect("it ends in time");
        assert_eq!(ran.status.and_then(|s| s.code()), Some(3));
        assert!(!ran.success());
        assert_eq!((&ran.stdout[..], &ran.stderr[..]), (&b"ou"[..], &b"er"[..]));
    }

    /// Every line, without its ending (`\n` or `\r\n`), the last one too; a byte that isn't
    /// UTF-8 is replaced and the reading goes on.
    #[tokio::test]
    async fn every_stderr_line_is_read_whatever_its_bytes() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", r"printf 'one\r\nt\377o\nlast' >&2"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = ChildStderr::from_std(child.stderr.take().unwrap()).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        each_stderr_line(stderr, move |line| drop(tx.send(line)));
        let mut lines = Vec::new();
        while let Some(line) = rx.recv().await {
            lines.push(line);
        }
        child.wait().unwrap();
        assert_eq!(lines, ["one", "t\u{FFFD}o", "last"]);
    }

    /// A line with no end in sight comes in bounded pieces, nothing lost.
    #[tokio::test]
    async fn a_long_stderr_line_comes_in_pieces() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "head -c 100000 /dev/zero | tr '\\0' x >&2"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = ChildStderr::from_std(child.stderr.take().unwrap()).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        each_stderr_line(stderr, move |line| {
            let _ = tx.send(line.len());
        });
        let mut lens = Vec::new();
        while let Some(len) = rx.recv().await {
            lens.push(len);
        }
        child.wait().unwrap();
        assert_eq!(lens, [65536, 100000 - 65536]);
    }
}
