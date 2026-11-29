//! Handing the daemon's listening socket and brain lock to the next image of itself, so a
//! restart into a new build keeps the same pid, refuses no connection and never lets the
//! lock go.
//!
//! The old image clears close-on-exec on both and execs with their numbers in the
//! environment ([`reexec`]); the new one takes them back before it starts any thread
//! ([`take_inherited`]), then closes whatever else it was left by accident
//! ([`close_inherited_except`]).

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd, RawFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;

use crate::sys;

/// The listening socket's descriptor number.
const LISTEN_FDS: &str = "MOA_LISTEN_FDS";
/// The brain lock's descriptor number.
const LOCK_FD: &str = "MOA_LOCK_FD";
/// The build of the image that handed them over.
const REEXEC_FROM: &str = "MOA_REEXEC_FROM";

/// What the previous image of this process handed over across its re-exec.
#[derive(Debug)]
pub struct Inherited {
    /// The daemon's listening socket, still bound and listening: connections made during
    /// the handoff wait in its backlog.
    pub listener: UnixListener,
    /// The brain lock's file, still locked: it is the same open file.
    pub lock: File,
    /// The previous image's build id.
    pub from_build: String,
}

/// Takes what a [`reexec`] handed over, and removes its variables so nothing this process
/// starts sees them. `None` when this process wasn't started that way; an error when the
/// variables are incomplete or don't name open descriptors. Both descriptors are
/// close-on-exec again.
///
/// # Safety
///
/// A safe function with one rule: call it first thing in `main`, before any thread starts
/// (the tokio runtime included). It changes the environment, which no other thread may
/// read meanwhile, and it takes ownership of descriptors by number, which nothing else may
/// own yet.
pub fn take_inherited() -> io::Result<Option<Inherited>> {
    adopt(
        sys::take_env(LISTEN_FDS),
        sys::take_env(LOCK_FD),
        sys::take_env(REEXEC_FROM),
    )
}

/// Closes every descriptor above the standard streams except `keep`. A process can be
/// started holding descriptors nobody meant it to have: a pipe of its caller's (a shell's
/// `$(…)`), or one another thread of the caller made while it spawned (macOS sets
/// close-on-exec only after the pipe exists). A daemon that kept such a pipe would hold it
/// for its whole life, and whoever reads the other end would never see it end.
///
/// It is safe to call, with one rule, as [`take_inherited`] has: call it first thing in
/// `main`, after `take_inherited` and before any thread starts or anything else opens a
/// descriptor. It closes descriptors by number, so nothing but what `keep` names may own
/// one yet.
pub fn close_inherited_except(keep: &[RawFd]) -> io::Result<()> {
    sys::close_all_except(keep)
}

/// `take_inherited` with the three variables' values passed in.
fn adopt(
    listener: Option<OsString>,
    lock: Option<OsString>,
    from: Option<OsString>,
) -> io::Result<Option<Inherited>> {
    if listener.is_none() && lock.is_none() && from.is_none() {
        return Ok(None);
    }
    let listener = number(listener, "socket")?;
    let lock = number(lock, "lock")?;
    let from_build = from
        .and_then(|f| f.into_string().ok())
        .ok_or_else(|| handoff_error("no usable build"))?;
    // Two owners of one number would close it twice.
    if listener == lock {
        return Err(handoff_error("one thing as both its socket and its lock"));
    }
    Ok(Some(Inherited {
        listener: sys::adopt_inherited(listener)?.into(),
        lock: sys::adopt_inherited(lock)?.into(),
        from_build,
    }))
}

/// The descriptor number a variable held, for the `what` it names.
fn number(value: Option<OsString>, what: &str) -> io::Result<RawFd> {
    value
        .and_then(|v| v.to_str()?.parse().ok())
        .ok_or_else(|| handoff_error(&format!("no usable {what}")))
}

fn handoff_error(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the restart handed over {what}"),
    )
}

/// Keeps `fd` open across this process's next exec (clears its close-on-exec flag).
pub fn keep_open(fd: BorrowedFd<'_>) -> io::Result<()> {
    sys::set_cloexec(&fd, false)
}

/// Replaces this process with `exe args`, handing it `listener` and `lock` (kept open and
/// named in the environment) and `from_build`, for [`take_inherited`] to take back. Returns
/// only if it failed, with both descriptors close-on-exec again.
pub fn reexec(
    exe: &Path,
    args: &[&str],
    listener: BorrowedFd<'_>,
    lock: BorrowedFd<'_>,
    from_build: &str,
) -> io::Error {
    let e = match keep_open(listener).and_then(|()| keep_open(lock)) {
        Err(e) => e,
        Ok(()) => Command::new(exe)
            .args(args)
            .env(LISTEN_FDS, listener.as_raw_fd().to_string())
            .env(LOCK_FD, lock.as_raw_fd().to_string())
            .env(REEXEC_FROM, from_build)
            .exec(),
    };
    // Still this image: nothing it starts from here may inherit them. The exec's error is
    // the one to report.
    let _ = sys::set_cloexec(&listener, true);
    let _ = sys::set_cloexec(&lock, true);
    e
}

#[cfg(test)]
mod tests {
    use std::fs::TryLockError;
    use std::io::{Read as _, Write as _};
    use std::os::fd::AsFd as _;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    /// How long the round trip's child may take.
    const LIMIT: Duration = Duration::from_secs(10);

    /// Set only in the round trip's child, to the directory it works in.
    const CHILD_DIR: &str = "MOA_TEST_HANDOFF_DIR";
    const CHILD: &str = "inherit::tests::handoff_child";
    const CHILD_ARGS: [&str; 4] = ["--exact", CHILD, "--nocapture", "--test-threads=1"];
    const CLOSE_CHILD: &str = "inherit::tests::close_child";
    const LISTED_CHILD: &str = "inherit::tests::listed_close_child";

    #[test]
    fn nothing_is_inherited_without_the_variables() {
        assert!(take_inherited().unwrap().is_none());
    }

    #[test]
    fn incomplete_or_clashing_variables_are_refused() {
        let v = |s: &str| Some(OsString::from(s));
        let err = adopt(v("7"), None, v("b")).unwrap_err().to_string();
        assert_eq!(err, "the restart handed over no usable lock");
        let err = adopt(v("x"), v("8"), v("b")).unwrap_err().to_string();
        assert_eq!(err, "the restart handed over no usable socket");
        let err = adopt(v("7"), v("8"), None).unwrap_err().to_string();
        assert_eq!(err, "the restart handed over no usable build");
        // Refused before either is taken: nothing here owns 7.
        let err = adopt(v("7"), v("7"), v("b")).unwrap_err().to_string();
        assert!(err.contains("both its socket and its lock"), "{err}");
    }

    /// Runs the test `name` as a child process (never this one) with `CHILD_DIR` set to
    /// `dir`, and waits for it to succeed; what it printed.
    fn run_child(name: &str, dir: &Path) -> String {
        // Files, not pipes: a child that never exits can't also fill a pipe nobody reads.
        let (out, err) = (dir.join("out"), dir.join("err"));
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(CHILD_DIR, dir)
            .env_remove(LISTEN_FDS)
            .env_remove(LOCK_FD)
            .env_remove(REEXEC_FROM)
            .stdin(Stdio::null())
            .stdout(File::create(&out).unwrap())
            .stderr(File::create(&err).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + LIMIT;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let text = std::fs::read_to_string(&out).unwrap();
        let err = std::fs::read_to_string(&err).unwrap();
        let status = status.unwrap_or_else(|| panic!("the child hung:\n{text}\n{err}"));
        assert!(status.success(), "{text}\n{err}");
        text
    }

    fn temp_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// Runs `handoff_child`, which re-execs itself holding a listener and a lock.
    #[test]
    fn the_listener_and_the_lock_survive_a_reexec() {
        let tmp = temp_dir();
        let text = run_child(CHILD, tmp.path());
        let pids: Vec<&str> = text
            .lines()
            .filter_map(|l| Some(l.split_once("handoff pid ")?.1))
            .collect();
        assert_eq!(pids.len(), 2, "both images ran: {text}");
        assert_eq!(pids[0], pids[1], "one process: {text}");
        assert!(text.contains("closed again after a failed exec"), "{text}");
        assert!(text.contains("handoff ok"), "{text}");
    }

    /// Runs `close_child`, which closes all but one of the descriptors it opened.
    #[test]
    fn only_the_kept_descriptors_stay_open() {
        let tmp = temp_dir();
        let text = run_child(CLOSE_CHILD, tmp.path());
        assert!(text.contains("close ok"), "{text}");
    }

    /// The same, by the `/dev/fd` listing alone: on Linux, the way taken when `close_range`
    /// fails.
    #[test]
    fn the_listing_keeps_only_the_kept_descriptors() {
        let tmp = temp_dir();
        let text = run_child(LISTED_CHILD, tmp.path());
        assert!(text.contains("close ok"), "{text}");
    }

    /// Whether descriptor `fd` is open in this process.
    fn is_open(fd: RawFd) -> bool {
        Path::new(&format!("/dev/fd/{fd}")).exists()
    }

    /// A close's child: it opens four files in `dir`, the second and fourth left open
    /// across an exec as an inherited one would be, keeps the second, and closes the rest
    /// with `close`.
    fn close_check(dir: &Path, close: fn(&[RawFd]) -> io::Result<()>) {
        let files: Vec<File> = (0..4)
            .map(|i| File::create(dir.join(format!("f{i}"))).unwrap())
            .collect();
        keep_open(files[1].as_fd()).unwrap();
        keep_open(files[3].as_fd()).unwrap();
        // Numbers only from here: the close takes them from their owners.
        let fds: Vec<RawFd> = files
            .into_iter()
            .map(std::os::fd::IntoRawFd::into_raw_fd)
            .collect();
        assert!(fds.iter().all(|&fd| is_open(fd)), "{fds:?}");
        close(&[fds[1]]).unwrap();
        for (i, &fd) in fds.iter().enumerate() {
            assert_eq!(is_open(fd), i == 1, "descriptor {i} ({fd})");
        }
        // The standard streams stay: this line still reaches the parent.
        println!("close ok");
    }

    /// [`close_check`] of `close_inherited_except`. Without `CHILD_DIR` (any ordinary run)
    /// it does nothing.
    #[test]
    fn close_child() {
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            close_check(Path::new(&dir), close_inherited_except);
        }
    }

    /// [`close_check`] of the listing alone. Without `CHILD_DIR` it does nothing.
    #[test]
    fn listed_close_child() {
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            close_check(Path::new(&dir), sys::close_listed_except);
        }
    }

    /// Whether a process this one starts now inherits descriptor `fd`.
    fn a_child_inherits(fd: BorrowedFd<'_>) -> bool {
        Command::new("/bin/sh")
            .args(["-c", &format!("[ -e /dev/fd/{} ]", fd.as_raw_fd())])
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// The round trip's child, in two images around a re-exec. Without `CHILD_DIR` (any
    /// ordinary run) it does nothing.
    #[test]
    fn handoff_child() {
        let Some(dir) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
            return;
        };
        println!("handoff pid {}", std::process::id());
        std::io::stdout().flush().unwrap();
        match take_inherited().unwrap() {
            None => {
                let listener = UnixListener::bind(dir.join("sock")).unwrap();
                let lock = File::create(dir.join("lock")).unwrap();
                lock.try_lock().unwrap();
                // Connected before the handoff; accepted only after it.
                let mut early = UnixStream::connect(dir.join("sock")).unwrap();
                early.write_all(b"before").unwrap();

                // A failed exec leaves both close-on-exec again.
                keep_open(listener.as_fd()).unwrap();
                assert!(
                    a_child_inherits(listener.as_fd()),
                    "the probe sees a kept one"
                );
                let e = reexec(
                    &dir.join("no-such-moa"),
                    &[],
                    listener.as_fd(),
                    lock.as_fd(),
                    "the-old-build",
                );
                assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "{e}");
                assert!(!a_child_inherits(listener.as_fd()));
                assert!(!a_child_inherits(lock.as_fd()));
                println!("closed again after a failed exec");

                let exe = std::env::current_exe().unwrap();
                let e = reexec(
                    &exe,
                    &CHILD_ARGS,
                    listener.as_fd(),
                    lock.as_fd(),
                    "the-old-build",
                );
                panic!("the re-exec failed: {e}");
            }
            Some(got) => {
                assert_eq!(got.from_build, "the-old-build");
                // Never waits: the connection and its bytes are already there, so a lost
                // one fails here (WouldBlock) rather than hanging.
                got.listener.set_nonblocking(true).unwrap();
                let (mut conn, _) = got.listener.accept().unwrap();
                conn.set_nonblocking(true).unwrap();
                let mut said = String::new();
                conn.read_to_string(&mut said).unwrap();
                assert_eq!(said, "before");
                let other = File::open(dir.join("lock")).unwrap();
                assert!(
                    matches!(other.try_lock(), Err(TryLockError::WouldBlock)),
                    "the lock is still held"
                );
                println!("handoff ok");
            }
        }
    }
}
